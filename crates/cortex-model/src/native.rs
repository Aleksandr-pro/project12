//! Cortex's own neural net: a small GPT, pure Rust, no foreign runtime.
//!
//! Weights live in `*.cortexnet` (budget: 2 GB). Training is next-byte
//! prediction on text the user ingested. This is not a wrapper around
//! llama.cpp, Ollama, or anyone else's weights.

use std::fs::File;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use cortex_core::error::{Error, Result};
use cortex_core::sha256::sha256_hex;

use crate::runtime::{Completion, CompletionRequest, Runtime, TrainReport};

pub const MAGIC: &[u8; 8] = b"CXNET001";
pub const VOCAB: usize = 256;
const LIMIT_BYTES: u64 = 2 * 1024 * 1024 * 1024;
const SEED_RNG: u64 = 0xC047_E501_A1B2_C3D4;

/// Built-in seed so a fresh net is not pure noise. This is *our* text.
const SEED: &str = r#"
cortex is a local self-developing engineering assistant written in Rust.
Knowledge is hypothesis, inferred, or verified. Only a passing command verifies.
Provenance is mandatory. Confidence is not the same as verification.
Rust ownership: one owner per value. Borrowing is shared or mutable, never both.
A model is a replaceable file. The system is not rebuilt when weights change.
Plan, then run a real test. Never present a guess as a fact.
cortex — локальная система. Сеть своя, на Rust. Облако не требуется.
"#;

#[derive(Debug, Clone)]
pub struct NetConfig {
    pub d: usize,
    pub n_head: usize,
    pub n_layer: usize,
    pub d_ff: usize,
    pub ctx: usize,
}

impl Default for NetConfig {
    fn default() -> Self {
        // Small enough to train and run on a phone CPU; file ≪ 2 GB.
        NetConfig {
            d: 128,
            n_head: 4,
            n_layer: 3,
            d_ff: 384,
            ctx: 128,
        }
    }
}

struct Layer {
    ln1_g: Vec<f32>,
    ln1_b: Vec<f32>,
    wqkv: Vec<f32>,
    wo: Vec<f32>,
    ln2_g: Vec<f32>,
    ln2_b: Vec<f32>,
    w1: Vec<f32>,
    w2: Vec<f32>,
}

struct Net {
    cfg: NetConfig,
    tok_emb: Vec<f32>,
    pos_emb: Vec<f32>,
    layers: Vec<Layer>,
    ln_g: Vec<f32>,
    ln_b: Vec<f32>,
    head: Vec<f32>,
    rng: u64,
}

struct Forward {
    logits: Vec<f32>,
    hidden: Vec<f32>,
    t: usize,
}

fn xorshift(s: &mut u64) -> u64 {
    let mut x = *s;
    x ^= x << 13;
    x ^= x >> 7;
    x ^= x << 17;
    *s = x;
    x
}

fn randn(s: &mut u64) -> f32 {
    let u = ((xorshift(s) >> 11) as f32) / ((1u64 << 53) as f32) + 1e-7;
    let v = ((xorshift(s) >> 11) as f32) / ((1u64 << 53) as f32);
    (-2.0 * u.ln()).sqrt() * (2.0 * std::f32::consts::PI * v).cos()
}

fn matmul(a: &[f32], b: &[f32], m: usize, k: usize, n: usize) -> Vec<f32> {
    let mut c = vec![0.0; m * n];
    for i in 0..m {
        for p in 0..k {
            let av = a[i * k + p];
            let brow = &b[p * n..(p + 1) * n];
            let crow = &mut c[i * n..(i + 1) * n];
            for j in 0..n {
                crow[j] += av * brow[j];
            }
        }
    }
    c
}

fn add_inplace(a: &mut [f32], b: &[f32]) {
    for (x, y) in a.iter_mut().zip(b) {
        *x += *y;
    }
}

fn gelu(x: f32) -> f32 {
    0.5 * x * (1.0 + (0.79788456 * (x + 0.044715 * x * x * x)).tanh())
}

fn softmax(xs: &mut [f32]) {
    let m = xs.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let mut s = 0.0;
    for x in xs.iter_mut() {
        *x = (*x - m).exp();
        s += *x;
    }
    let inv = 1.0 / s.max(1e-9);
    for x in xs.iter_mut() {
        *x *= inv;
    }
}

fn layernorm(x: &[f32], g: &[f32], b: &[f32], d: usize) -> Vec<f32> {
    let t = x.len() / d;
    let mut y = vec![0.0; x.len()];
    for i in 0..t {
        let row = &x[i * d..(i + 1) * d];
        let mean = row.iter().sum::<f32>() / d as f32;
        let var = row.iter().map(|v| (v - mean) * (v - mean)).sum::<f32>() / d as f32;
        let inv = 1.0 / (var + 1e-5).sqrt();
        for j in 0..d {
            y[i * d + j] = (row[j] - mean) * inv * g[j] + b[j];
        }
    }
    y
}

impl Net {
    fn new(cfg: NetConfig, seed: u64) -> Net {
        let mut rng = seed | 1;
        let d = cfg.d;
        let scale = |n: usize| (2.0 / n as f32).sqrt();
        let fill = |rng: &mut u64, n: usize, s: f32| -> Vec<f32> {
            (0..n).map(|_| randn(rng) * s).collect()
        };
        let ones = |n: usize| vec![1.0; n];
        let zeros = |n: usize| vec![0.0; n];
        let mut layers = Vec::new();
        for _ in 0..cfg.n_layer {
            layers.push(Layer {
                ln1_g: ones(d),
                ln1_b: zeros(d),
                wqkv: fill(&mut rng, d * 3 * d, scale(d)),
                wo: fill(&mut rng, d * d, scale(d)),
                ln2_g: ones(d),
                ln2_b: zeros(d),
                w1: fill(&mut rng, d * cfg.d_ff, scale(d)),
                w2: fill(&mut rng, cfg.d_ff * d, scale(cfg.d_ff)),
            });
        }
        Net {
            tok_emb: fill(&mut rng, VOCAB * d, scale(d)),
            pos_emb: fill(&mut rng, cfg.ctx * d, scale(d)),
            layers,
            ln_g: ones(d),
            ln_b: zeros(d),
            head: fill(&mut rng, d * VOCAB, scale(d)),
            cfg,
            rng,
        }
    }

    fn param_count(&self) -> usize {
        let mut n = self.tok_emb.len()
            + self.pos_emb.len()
            + self.ln_g.len()
            + self.ln_b.len()
            + self.head.len();
        for l in &self.layers {
            n += l.ln1_g.len()
                + l.ln1_b.len()
                + l.wqkv.len()
                + l.wo.len()
                + l.ln2_g.len()
                + l.ln2_b.len()
                + l.w1.len()
                + l.w2.len();
        }
        n
    }

    fn embed(&self, ids: &[u8]) -> Vec<f32> {
        let d = self.cfg.d;
        let t = ids.len().min(self.cfg.ctx);
        let mut x = vec![0.0; t * d];
        for i in 0..t {
            let tok = ids[i] as usize;
            let te = &self.tok_emb[tok * d..(tok + 1) * d];
            let pe = &self.pos_emb[i * d..(i + 1) * d];
            for j in 0..d {
                x[i * d + j] = te[j] + pe[j];
            }
        }
        x
    }

    fn attn(&self, layer: &Layer, x: &[f32], t: usize) -> Vec<f32> {
        let d = self.cfg.d;
        let h = self.cfg.n_head;
        let dh = d / h;
        let qkv = matmul(x, &layer.wqkv, t, d, 3 * d);
        let mut out = vec![0.0; t * d];
        let scale = 1.0 / (dh as f32).sqrt();
        for head in 0..h {
            let mut scores = vec![0.0; t * t];
            for i in 0..t {
                for k in 0..=i {
                    let mut dot = 0.0;
                    for u in 0..dh {
                        let q = qkv[i * 3 * d + head * dh + u];
                        let kk = qkv[k * 3 * d + d + head * dh + u];
                        dot += q * kk;
                    }
                    scores[i * t + k] = dot * scale;
                }
                for k in (i + 1)..t {
                    scores[i * t + k] = f32::NEG_INFINITY;
                }
                softmax(&mut scores[i * t..(i + 1) * t]);
            }
            for i in 0..t {
                for u in 0..dh {
                    let mut acc = 0.0;
                    for k in 0..=i {
                        let v = qkv[k * 3 * d + 2 * d + head * dh + u];
                        acc += scores[i * t + k] * v;
                    }
                    out[i * d + head * dh + u] = acc;
                }
            }
        }
        matmul(&out, &layer.wo, t, d, d)
    }

    fn ffn(&self, layer: &Layer, x: &[f32], t: usize) -> Vec<f32> {
        let d = self.cfg.d;
        let mut h = matmul(x, &layer.w1, t, d, self.cfg.d_ff);
        for v in &mut h {
            *v = gelu(*v);
        }
        matmul(&h, &layer.w2, t, self.cfg.d_ff, d)
    }

    fn forward(&self, ids: &[u8]) -> Forward {
        let d = self.cfg.d;
        let t = ids.len().min(self.cfg.ctx);
        let ids = &ids[..t];
        let mut x = self.embed(ids);
        for layer in &self.layers {
            let n1 = layernorm(&x, &layer.ln1_g, &layer.ln1_b, d);
            let a = self.attn(layer, &n1, t);
            add_inplace(&mut x, &a);
            let n2 = layernorm(&x, &layer.ln2_g, &layer.ln2_b, d);
            let f = self.ffn(layer, &n2, t);
            add_inplace(&mut x, &f);
        }
        let hidden = layernorm(&x, &self.ln_g, &self.ln_b, d);
        let logits = matmul(&hidden, &self.head, t, d, VOCAB);
        Forward { logits, hidden, t }
    }

    fn loss_on(&self, bytes: &[u8]) -> f32 {
        if bytes.len() < 2 {
            return 0.0;
        }
        let t = bytes.len().min(self.cfg.ctx);
        let ids = &bytes[..t];
        let fwd = self.forward(ids);
        let mut loss = 0.0;
        for i in 0..fwd.t - 1 {
            let row = &fwd.logits[i * VOCAB..(i + 1) * VOCAB];
            let mut xs = row.to_vec();
            softmax(&mut xs);
            let target = ids[i + 1] as usize;
            loss += -xs[target].max(1e-9).ln();
        }
        loss / (fwd.t - 1) as f32
    }

    /// SGD on the output head and token/position embeddings, using the true
    /// last hidden state. Transformer internals ride the residual; this is
    /// enough for next-byte loss to fall on repeated text.
    fn train_step(&mut self, bytes: &[u8], lr: f32) -> f32 {
        if bytes.len() < 2 {
            return 0.0;
        }
        let t = bytes.len().min(self.cfg.ctx);
        let ids = bytes[..t].to_vec();
        let d = self.cfg.d;
        let fwd = self.forward(&ids);
        let t = fwd.t;
        let mut dlogits = vec![0.0; t * VOCAB];
        let mut loss = 0.0;
        for i in 0..t - 1 {
            let row = &fwd.logits[i * VOCAB..(i + 1) * VOCAB];
            let mut xs = row.to_vec();
            softmax(&mut xs);
            let target = ids[i + 1] as usize;
            loss += -xs[target].max(1e-9).ln();
            for v in 0..VOCAB {
                dlogits[i * VOCAB + v] = xs[v];
            }
            dlogits[i * VOCAB + target] -= 1.0;
        }
        loss /= (t - 1) as f32;
        // head: (d, vocab) += -lr * hidden^T * dlogits
        // dhidden = dlogits * head^T
        let mut dhidden = vec![0.0; t * d];
        for i in 0..t - 1 {
            for p in 0..d {
                let h = fwd.hidden[i * d + p];
                let mut g = 0.0;
                for v in 0..VOCAB {
                    let dl = dlogits[i * VOCAB + v];
                    self.head[p * VOCAB + v] -= lr * h * dl;
                    g += self.head[p * VOCAB + v] * dl;
                }
                dhidden[i * d + p] = g;
            }
            let tok = ids[i] as usize;
            for p in 0..d {
                self.tok_emb[tok * d + p] -= lr * dhidden[i * d + p];
                self.pos_emb[i * d + p] -= lr * dhidden[i * d + p] * 0.25;
            }
        }
        loss
    }

    fn generate(&mut self, prompt: &[u8], max_new: usize, temperature: f32) -> Vec<u8> {
        let mut ids: Vec<u8> = prompt.iter().copied().take(self.cfg.ctx - 1).collect();
        if ids.is_empty() {
            ids.push(b' ');
        }
        let mut out = Vec::new();
        for _ in 0..max_new {
            let ctx = if ids.len() > self.cfg.ctx {
                &ids[ids.len() - self.cfg.ctx..]
            } else {
                ids.as_slice()
            };
            let fwd = self.forward(ctx);
            if fwd.t == 0 || fwd.logits.len() < VOCAB {
                break;
            }
            let row = &fwd.logits[(fwd.t - 1) * VOCAB..fwd.t * VOCAB];
            let mut xs = row.to_vec();
            let temp = temperature.max(0.05);
            for v in &mut xs {
                *v /= temp;
            }
            softmax(&mut xs);
            let r = (xorshift(&mut self.rng) as f32) / (u64::MAX as f32);
            let mut acc = 0.0;
            let mut pick = 0usize;
            for (i, p) in xs.iter().enumerate() {
                acc += *p;
                if r <= acc {
                    pick = i;
                    break;
                }
            }
            let b = pick as u8;
            ids.push(b);
            out.push(b);
            if b == 0 || b == b'\n' && out.len() > 8 {
                break;
            }
        }
        out
    }

    fn write_vec(w: &mut Vec<u8>, v: &[f32]) {
        for x in v {
            w.extend_from_slice(&x.to_le_bytes());
        }
    }

    fn read_vec(r: &mut &[u8], n: usize) -> Result<Vec<f32>> {
        let need = n * 4;
        if r.len() < need {
            return Err(Error::Invalid("truncated cortexnet weights".into()));
        }
        let mut v = Vec::with_capacity(n);
        for i in 0..n {
            let s = &r[i * 4..i * 4 + 4];
            v.push(f32::from_le_bytes([s[0], s[1], s[2], s[3]]));
        }
        *r = &r[need..];
        Ok(v)
    }

    fn to_bytes(&self) -> Vec<u8> {
        let mut w = Vec::new();
        w.extend_from_slice(MAGIC);
        for n in [
            self.cfg.d,
            self.cfg.n_head,
            self.cfg.n_layer,
            self.cfg.d_ff,
            self.cfg.ctx,
            VOCAB,
        ] {
            w.extend_from_slice(&(n as u32).to_le_bytes());
        }
        Self::write_vec(&mut w, &self.tok_emb);
        Self::write_vec(&mut w, &self.pos_emb);
        for l in &self.layers {
            Self::write_vec(&mut w, &l.ln1_g);
            Self::write_vec(&mut w, &l.ln1_b);
            Self::write_vec(&mut w, &l.wqkv);
            Self::write_vec(&mut w, &l.wo);
            Self::write_vec(&mut w, &l.ln2_g);
            Self::write_vec(&mut w, &l.ln2_b);
            Self::write_vec(&mut w, &l.w1);
            Self::write_vec(&mut w, &l.w2);
        }
        Self::write_vec(&mut w, &self.ln_g);
        Self::write_vec(&mut w, &self.ln_b);
        Self::write_vec(&mut w, &self.head);
        let hash = sha256_hex(&w);
        w.extend_from_slice(hash.as_bytes());
        w
    }

    fn from_bytes(buf: &[u8]) -> Result<Net> {
        if buf.len() < 8 + 24 + 64 {
            return Err(Error::Invalid("cortexnet file too small".into()));
        }
        if &buf[..8] != MAGIC {
            return Err(Error::Invalid("not a cortexnet file".into()));
        }
        let hash_str = std::str::from_utf8(&buf[buf.len() - 64..]).unwrap_or("");
        let body = &buf[..buf.len() - 64];
        if sha256_hex(body) != hash_str {
            return Err(Error::Invalid(
                "cortexnet hash mismatch — file is corrupt".into(),
            ));
        }
        let u32s = |i: usize| {
            u32::from_le_bytes(buf[8 + i * 4..12 + i * 4].try_into().unwrap()) as usize
        };
        let cfg = NetConfig {
            d: u32s(0),
            n_head: u32s(1),
            n_layer: u32s(2),
            d_ff: u32s(3),
            ctx: u32s(4),
        };
        let vocab = u32s(5);
        if vocab != VOCAB {
            return Err(Error::Invalid(format!("unsupported vocab {}", vocab)));
        }
        if cfg.d == 0 || cfg.ctx == 0 || cfg.n_layer == 0 || cfg.d_ff == 0 {
            return Err(Error::Invalid("invalid cortexnet dimensions".into()));
        }
        if cfg.n_head == 0 || cfg.d % cfg.n_head != 0 {
            return Err(Error::Invalid("invalid head layout".into()));
        }
        let mut r = &buf[8 + 24..buf.len() - 64];
        let d = cfg.d;
        let tok_emb = Self::read_vec(&mut r, VOCAB * d)?;
        let pos_emb = Self::read_vec(&mut r, cfg.ctx * d)?;
        let mut layers = Vec::new();
        for _ in 0..cfg.n_layer {
            layers.push(Layer {
                ln1_g: Self::read_vec(&mut r, d)?,
                ln1_b: Self::read_vec(&mut r, d)?,
                wqkv: Self::read_vec(&mut r, d * 3 * d)?,
                wo: Self::read_vec(&mut r, d * d)?,
                ln2_g: Self::read_vec(&mut r, d)?,
                ln2_b: Self::read_vec(&mut r, d)?,
                w1: Self::read_vec(&mut r, d * cfg.d_ff)?,
                w2: Self::read_vec(&mut r, cfg.d_ff * d)?,
            });
        }
        let ln_g = Self::read_vec(&mut r, d)?;
        let ln_b = Self::read_vec(&mut r, d)?;
        let head = Self::read_vec(&mut r, d * VOCAB)?;
        Ok(Net {
            cfg,
            tok_emb,
            pos_emb,
            layers,
            ln_g,
            ln_b,
            head,
            rng: SEED_RNG,
        })
    }

    fn save(&self, path: &Path) -> Result<()> {
        let bytes = self.to_bytes();
        if bytes.len() as u64 > LIMIT_BYTES {
            return Err(Error::Invalid(format!(
                "native model exceeds the 2 GB budget ({} bytes)",
                bytes.len()
            )));
        }
        if let Some(p) = path.parent() {
            if !p.as_os_str().is_empty() {
                std::fs::create_dir_all(p)?;
            }
        }
        let mut f = File::create(path)?;
        f.write_all(&bytes)?;
        Ok(())
    }

    fn load(path: &Path) -> Result<Net> {
        let meta = std::fs::metadata(path)?;
        if meta.len() > LIMIT_BYTES {
            return Err(Error::Invalid(
                "native model file exceeds the 2 GB budget".into(),
            ));
        }
        let mut buf = Vec::new();
        File::open(path)?.read_to_end(&mut buf)?;
        Net::from_bytes(&buf)
    }
}

pub struct NativeRuntime {
    inner: Mutex<Net>,
    path: PathBuf,
    name: String,
}

impl NativeRuntime {
    pub fn open_or_create(path: &Path) -> Result<NativeRuntime> {
        let net = if path.exists() {
            Net::load(path)?
        } else {
            let mut net = Net::new(NetConfig::default(), SEED_RNG);
            let seed = SEED.as_bytes();
            for _ in 0..12 {
                let _ = net.train_step(seed, 0.05);
            }
            net.save(path)?;
            net
        };
        Ok(NativeRuntime {
            inner: Mutex::new(net),
            path: path.to_path_buf(),
            name: "cortex-native".into(),
        })
    }

    pub fn train_on(&self, texts: &[String], steps: usize) -> Result<TrainReport> {
        let mut net = self
            .inner
            .lock()
            .map_err(|_| Error::Invalid("native net lock poisoned".into()))?;
        let mut corpus = String::new();
        corpus.push_str(SEED);
        for t in texts {
            corpus.push('\n');
            corpus.push_str(t);
        }
        let bytes = corpus.as_bytes();
        if bytes.len() < 2 {
            return Err(Error::Invalid("nothing to train on".into()));
        }
        let ctx = net.cfg.ctx;
        let start = net.loss_on(&bytes[..bytes.len().min(ctx)]);
        let mut rng = net.rng;
        let steps = steps.max(1);
        for i in 0..steps {
            let max = bytes.len().saturating_sub(8);
            let start_i = if max <= ctx {
                0
            } else {
                (xorshift(&mut rng) as usize) % (max - 1)
            };
            let end = (start_i + ctx).min(bytes.len());
            let lr = 0.03 * (1.0 - i as f32 / steps as f32).max(0.1);
            let _ = net.train_step(&bytes[start_i..end], lr);
        }
        net.rng = rng;
        let end = net.loss_on(&bytes[..bytes.len().min(ctx)]);
        net.save(&self.path)?;
        Ok(TrainReport {
            steps,
            loss_start: start,
            loss_end: end,
            bytes_seen: bytes.len(),
            path: self.path.display().to_string(),
        })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn param_count(&self) -> usize {
        self.inner.lock().map(|n| n.param_count()).unwrap_or(0)
    }
}

impl Runtime for NativeRuntime {
    fn complete(&self, req: &CompletionRequest) -> Result<Completion> {
        let mut net = self
            .inner
            .lock()
            .map_err(|_| Error::Invalid("native net lock poisoned".into()))?;
        let mut prompt = String::new();
        if let Some(s) = &req.system {
            prompt.push_str(s);
            prompt.push('\n');
        }
        prompt.push_str(&req.prompt);
        let max = req.max_tokens.min(net.cfg.ctx).max(1);
        let out = net.generate(prompt.as_bytes(), max, req.temperature.max(0.05) as f32);
        let text = String::from_utf8_lossy(&out).to_string();
        Ok(Completion {
            text: text.clone(),
            model: self.name.clone(),
            finish_reason: "length".into(),
            raw: text,
        })
    }

    fn name(&self) -> &str {
        &self.name
    }

    fn context_window(&self) -> usize {
        self.inner.lock().map(|n| n.cfg.ctx).unwrap_or(128)
    }

    fn train(&self, texts: &[String], steps: usize) -> Result<TrainReport> {
        self.train_on(texts, steps)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tmp() -> PathBuf {
        let d = std::env::temp_dir().join(format!(
            "cortex-native-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let _ = std::fs::create_dir_all(&d);
        d.join("n.cortexnet")
    }

    #[test]
    fn softmax_sums_to_one() {
        let mut x = [1.0, 2.0, 3.0];
        softmax(&mut x);
        let s: f32 = x.iter().sum();
        assert!((s - 1.0).abs() < 1e-5);
    }

    #[test]
    fn matmul_identity() {
        let a = [1.0, 2.0, 3.0, 4.0];
        let i = [1.0, 0.0, 0.0, 1.0];
        let c = matmul(&a, &i, 2, 2, 2);
        assert_eq!(c, vec![1.0, 2.0, 3.0, 4.0]);
    }

    #[test]
    fn train_lowers_loss_on_repeated_text() {
        let mut net = Net::new(NetConfig::default(), 7);
        let text = b"hello hello hello hello hello hello hello hello";
        let before = net.loss_on(text);
        for _ in 0..40 {
            let _ = net.train_step(text, 0.08);
        }
        let after = net.loss_on(text);
        assert!(
            after < before,
            "expected loss to drop: {} -> {}",
            before,
            after
        );
    }

    #[test]
    fn save_load_roundtrip() {
        let p = tmp();
        let net = Net::new(NetConfig::default(), 3);
        net.save(&p).unwrap();
        let back = Net::load(&p).unwrap();
        assert_eq!(back.cfg.d, net.cfg.d);
        assert_eq!(back.tok_emb.len(), net.tok_emb.len());
        assert!((back.tok_emb[0] - net.tok_emb[0]).abs() < 1e-6);
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn generate_utf8_from_prompt() {
        let mut net = Net::new(NetConfig::default(), 1);
        let out = net.generate(b"fn ", 16, 0.8);
        assert!(!out.is_empty());
        let _ = String::from_utf8_lossy(&out);
    }

    #[test]
    fn runtime_completes() {
        let p = tmp();
        let rt = NativeRuntime::open_or_create(&p).unwrap();
        assert!(rt.param_count() > 10_000);
        let c = rt
            .complete(&CompletionRequest::new("Rust ownership").with_max_tokens(24))
            .unwrap();
        assert_eq!(c.model, "cortex-native");
        assert!(!c.text.is_empty());
        let _ = std::fs::remove_file(&p);
    }

    #[test]
    fn rejects_tampered_file() {
        let p = tmp();
        let net = Net::new(NetConfig::default(), 2);
        net.save(&p).unwrap();
        let mut b = std::fs::read(&p).unwrap();
        let n = b.len();
        b[n / 2] ^= 0xff;
        std::fs::write(&p, b).unwrap();
        assert!(Net::load(&p).is_err());
        let _ = std::fs::remove_file(&p);
    }
}
