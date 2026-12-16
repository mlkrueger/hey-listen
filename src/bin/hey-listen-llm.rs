//! The cleanup model, in a process of its own: llama.cpp, started by the main
//! program (`src/cleanup.rs`), which talks to it in JSON lines over stdin/stdout.
//!
//! It is a separate binary because whisper.cpp and llama.cpp each bring their own,
//! incompatible copy of ggml; linked into one program they crash. So this file must
//! not use the `hey_listen` library or `whisper_rs`.
//!
//!   hey-listen-llm <model.gguf> [--cpu]
//!   first line out:  {"ready":true,"gpu":true}  or  {"error":"…"}
//!   each line in:    {"messages":[{"role":"system","content":"…"},{"role":"user","content":"…"}]}
//!   each line out:   {"text":"…"}  or  {"error":"…"}

use std::io::{BufRead, Write};
use std::num::NonZeroU32;

use anyhow::{Context, Result, bail};
use llama_cpp_2::context::LlamaContext;
use llama_cpp_2::context::params::LlamaContextParams;
use llama_cpp_2::llama_backend::LlamaBackend;
use llama_cpp_2::llama_batch::LlamaBatch;
use llama_cpp_2::model::params::LlamaModelParams;
use llama_cpp_2::model::{LlamaChatMessage, LlamaChatTemplate, LlamaModel};
use llama_cpp_2::sampling::LlamaSampler;
use llama_cpp_2::token::LlamaToken;
use llama_cpp_2::{LogOptions, send_logs_to_tracing};
use serde_json::{Value, json};

/// Room for about ten minutes of speech in, and the same again out.
const N_CTX: u32 = 8192;
const N_BATCH: usize = 512;

struct Session<'m> {
    model: &'m LlamaModel,
    template: LlamaChatTemplate,
    ctx: LlamaContext<'m>,
    /// The tokens in the context now. The system prompt is the same every time, so
    /// the next request only evaluates what differs.
    cached: Vec<LlamaToken>,
}

impl Session<'_> {
    /// Answer the last message of a chat.
    fn complete(&mut self, messages: &[(String, String)]) -> Result<String> {
        let (_, last_message) = messages.last().context("no messages")?;
        let chat = messages
            .iter()
            .map(|(role, content)| LlamaChatMessage::new(role.clone(), content.clone()))
            .collect::<Result<Vec<_>, _>>()?;
        let prompt = self
            .model
            .apply_chat_template(&self.template, &chat, true)?;
        let vocab = self.model.vocab();
        let tokens = vocab.tokenize(prompt.as_bytes(), true, true);
        // The cleaned text is about as long as the dictation; leave it some slack.
        let last_tokens = vocab.tokenize(last_message.as_bytes(), false, false).len();
        let max_new = last_tokens * 3 / 2 + 64;
        if tokens.len() + max_new > N_CTX as usize {
            bail!("dictation too long for the cleanup model");
        }

        // Keep the common prefix (always leaving one token to evaluate), drop the rest.
        let common = self
            .cached
            .iter()
            .zip(&tokens)
            .take_while(|(a, b)| a == b)
            .count()
            .min(tokens.len() - 1);
        let trimmed = self
            .ctx
            .clear_kv_cache_seq(Some(0), Some(common as u32), None)
            .context("trimming the context")?;
        // Recurrent and hybrid models (LFM2, Granite "h") cannot drop part of their
        // state: start them from nothing.
        let keep = if trimmed {
            common
        } else {
            self.ctx.clear_kv_cache();
            0
        };
        self.cached.truncate(keep);

        let mut batch = LlamaBatch::new(N_BATCH, 1);
        let last = tokens.len() - 1;
        for chunk_start in (keep..tokens.len()).step_by(N_BATCH) {
            batch.clear();
            let chunk_end = (chunk_start + N_BATCH).min(tokens.len());
            for (i, tok) in tokens.iter().enumerate().take(chunk_end).skip(chunk_start) {
                batch.add(*tok, i as i32, &[0], i == last)?;
            }
            self.ctx.decode(&mut batch)?;
        }
        self.cached = tokens;

        let mut sampler = LlamaSampler::greedy();
        let mut out = Vec::new();
        for _ in 0..max_new {
            let tok = sampler.sample(&self.ctx, batch.n_tokens() - 1);
            if vocab.is_eog(tok) {
                break;
            }
            out.extend(vocab.token_to_piece(tok, false, None));
            batch.clear();
            batch.add(tok, self.cached.len() as i32, &[0], true)?;
            self.ctx.decode(&mut batch)?;
            self.cached.push(tok);
        }
        Ok(String::from_utf8_lossy(&out).trim().to_owned())
    }
}

fn reply(v: Value) {
    let mut out = std::io::stdout().lock();
    let _ = writeln!(out, "{v}");
    let _ = out.flush();
}

fn run() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let path = args
        .next()
        .context("usage: hey-listen-llm <model.gguf> [--cpu]")?;
    let cpu = args.any(|a| a == "--cpu");

    // llama.cpp is chatty on stderr, which is the main program's stderr too.
    if std::env::var_os("HEY_LISTEN_LLM_VERBOSE").is_none() {
        send_logs_to_tracing(LogOptions::default().with_logs_enabled(false));
    }
    let backend = LlamaBackend::init()?;
    let gpu = !cpu && backend.supports_gpu_offload();
    let params = LlamaModelParams::default().with_n_gpu_layers(if gpu { u32::MAX } else { 0 });
    let model = LlamaModel::load_from_file(&backend, &path, &params)
        .with_context(|| format!("loading {path}"))?;
    let template = model
        .chat_template(None)
        .context("the model has no chat template")?;
    let ctx = model.new_context(
        &backend,
        LlamaContextParams::default()
            .with_n_ctx(NonZeroU32::new(N_CTX))
            .with_n_batch(N_BATCH as u32),
    )?;
    let mut session = Session {
        model: &model,
        template,
        ctx,
        cached: Vec::new(),
    };
    reply(json!({"ready": true, "gpu": gpu}));

    for line in std::io::stdin().lock().lines() {
        let line = line?;
        if line.trim().is_empty() {
            continue;
        }
        let result = serde_json::from_str::<Value>(&line)
            .context("bad request")
            .and_then(|req| {
                let messages = req["messages"]
                    .as_array()
                    .context("request has no \"messages\"")?
                    .iter()
                    .map(|m| {
                        Some((
                            m["role"].as_str()?.to_owned(),
                            m["content"].as_str()?.to_owned(),
                        ))
                    })
                    .collect::<Option<Vec<_>>>()
                    .context("each message needs a role and content")?;
                session.complete(&messages)
            });
        match result {
            Ok(text) => reply(json!({"text": text})),
            Err(e) => {
                // The context may be half-written; start clean next time.
                session.ctx.clear_kv_cache();
                session.cached.clear();
                reply(json!({"error": format!("{e:#}")}));
            }
        }
    }
    Ok(())
}

fn main() {
    if let Err(e) = run() {
        reply(json!({"error": format!("{e:#}")}));
        std::process::exit(1);
    }
}
