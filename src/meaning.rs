//! Compares messages by meaning, in about a hundred languages, with a small model that runs in
//! this process. It only finds questions that mean the same: it cannot write anything.

use std::{fs, io::Write, path::Path};

use anyhow::{Context, Result, anyhow, bail};
use sha2::{Digest, Sha256};
use tokenizers::{Tokenizer, TruncationParams};
use tract_onnx::prelude::*;
use tracing::warn;

/// multilingual-e5-small by intfloat, MIT license, in its 8-bit version.
const SOURCE: &str = "https://huggingface.co/intfloat/multilingual-e5-small/resolve/614241f622f53c4eeff9890bdc4f31cfecc418b3/onnx";
const MODEL: &str = "model.onnx";
const WORDS: &str = "tokenizer.json";
const FILES: [(&str, &str, u64, &str); 2] = [
    (MODEL, "model_qint8_avx512_vnni.onnx", 118_346_824, "dd476dd0c2514e9b9be83aeb3853fac0763e0bdf4a71645407587d77c48a2d88"),
    (WORDS, "tokenizer.json", 17_082_730, "0b44a9d7b51c3c62626640cda0e2c2f70fdacdc25bbbd68038369d14ebdf4c39"),
];
/// Longer messages are cut: a question comes first, and time grows with length.
const MAX_TOKENS: usize = 128;

/// Limits chosen on two test sets of English, Tagalog and Taglish questions and checked on a
/// third. The model scores unrelated texts high too, so the lead over other entries matters most.
const SURE: f32 = 0.87;
const LEAD: f32 = 0.04;
/// Above the average of the other entries.
const CLOSE: f32 = 0.025;
/// Entries further than this behind the best are not worth offering.
const GAP: f32 = 0.04;

pub struct Meaning {
    model: Arc<TypedRunnableModel>,
    inputs: Vec<String>,
    tokenizer: Tokenizer,
    /// Entry number and vector, for every wording of every question.
    questions: Vec<(usize, Vec<f32>)>,
}

pub struct Ranked {
    /// The first is what they asked, as good as certain.
    pub sure: bool,
    /// Best first; empty when nothing is close.
    pub entries: Vec<usize>,
    /// The scores, for the log.
    pub why: String,
}

pub fn is_installed(dir: &Path) -> bool {
    FILES.iter().all(|(name, _, size, _)| fs::metadata(dir.join(name)).is_ok_and(|m| m.len() == *size))
}

impl Meaning {
    pub fn load<'a>(dir: &Path, questions: impl Iterator<Item = (usize, &'a str)>) -> Result<Self> {
        let mut tokenizer = Tokenizer::from_file(dir.join(WORDS)).map_err(|e| anyhow!("{e}"))?;
        tokenizer.with_padding(None);
        let cut = TruncationParams { max_length: MAX_TOKENS, ..Default::default() };
        tokenizer.with_truncation(Some(cut)).map_err(|e| anyhow!("{e}"))?;
        // The shapes noted in the file are looser than ours and would not fit.
        let mut model = tract_onnx::onnx().with_ignore_value_info(true).with_ignore_output_shapes(true)
            .model_for_path(dir.join(MODEL))?;
        let inputs: Vec<_> = model.input_outlets()?.iter().map(|o| model.node(o.node).name.clone()).collect();
        let length = model.symbols.sym("length");
        for i in 0..inputs.len() {
            model.set_input_fact(i, i64::fact([1.to_dim(), length.clone().into()]).into())?;
        }
        let model = model.into_optimized()?.into_runnable()?;
        let mut new = Self { model, inputs, tokenizer, questions: Vec::new() };
        new.questions = questions.map(|(i, q)| Ok((i, new.vector(q)?))).collect::<Result<_>>()?;
        Ok(new)
    }

    /// The meaning of a text, as a direction of length 1.
    fn vector(&self, text: &str) -> Result<Vec<f32>> {
        let encoded = self.tokenizer.encode(format!("query: {text}"), true).map_err(|e| anyhow!("{e}"))?;
        let ids: Vec<i64> = encoded.get_ids().iter().map(|i| *i as i64).collect();
        let shape = [1, ids.len()];
        let inputs = self.inputs.iter().map(|name| {
            let values = match name.as_str() {
                "input_ids" => ids.clone(),
                "attention_mask" => vec![1; ids.len()],
                _ => vec![0; ids.len()],
            };
            Ok(Tensor::from_shape(&shape, &values)?.into())
        }).collect::<TractResult<TVec<TValue>>>()?;
        let output = self.model.run(inputs)?;
        let output = output[0].to_plain_array_view::<f32>()?;
        let size = *output.shape().last().context("the model gave no result")?;
        let mut sum = vec![0.0; size];
        for (i, x) in output.iter().enumerate() {
            sum[i % size] += x;
        }
        let length = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
        sum.iter_mut().for_each(|x| *x /= length);
        Ok(sum)
    }

    pub fn rank(&self, message: &str) -> Ranked {
        let vector = match self.vector(message) {
            Ok(v) => v,
            Err(e) => {
                warn!("comparing meanings failed: {e:#}");
                return Ranked { sure: false, entries: Vec::new(), why: "the model failed".into() };
            }
        };
        let mut best: Vec<(f32, usize)> = Vec::new();
        for (entry, q) in &self.questions {
            let score = q.iter().zip(&vector).map(|(a, b)| a * b).sum::<f32>();
            match best.iter_mut().find(|b| b.1 == *entry) {
                Some(b) => b.0 = b.0.max(score),
                None => best.push((score, *entry)),
            }
        }
        judge(best)
    }
}

fn judge(mut scores: Vec<(f32, usize)>) -> Ranked {
    scores.sort_by(|a, b| b.0.total_cmp(&a.0));
    let (Some(first), others) = (scores.first().copied(), scores.get(1..).unwrap_or_default()) else {
        return Ranked { sure: false, entries: Vec::new(), why: String::new() };
    };
    // With nothing to compare to, only a very good match counts, and never as certain.
    let average = if others.is_empty() { SURE - CLOSE } else {
        others.iter().map(|s| s.0).sum::<f32>() / others.len() as f32
    };
    let sure = first.0 >= SURE && others.first().is_some_and(|second| first.0 - second.0 >= LEAD);
    let close = sure || first.0 - average >= CLOSE;
    let lead = others.first().map_or(0.0, |second| first.0 - second.0);
    let why = format!("best {:.3}, lead {lead:.3}, above average {:.3}", first.0, first.0 - average);
    let entries = if close {
        scores.iter().filter(|s| first.0 - s.0 <= GAP).map(|s| s.1).collect()
    } else {
        Vec::new()
    };
    Ranked { sure, entries, why }
}

/// Download the model, once. Files are kept only when they are exactly the expected ones.
pub async fn install(dir: &Path) -> Result<()> {
    if is_installed(dir) {
        println!("The model is already in {}.", dir.display());
        return Ok(());
    }
    fs::create_dir_all(dir)?;
    let client = reqwest::Client::builder().user_agent("chizchat-bot").build()?;
    for (name, remote, size, hash) in FILES {
        println!("Downloading {name} ({} MB) from huggingface.co ...", size / 1_000_000);
        let mut response = client.get(format!("{SOURCE}/{remote}")).send().await?.error_for_status()?;
        let part = dir.join(format!("{name}.part"));
        let mut file = fs::File::create(&part)?;
        let (mut hasher, mut done, mut shown) = (Sha256::new(), 0, 0);
        while let Some(chunk) = response.chunk().await? {
            hasher.update(&chunk);
            file.write_all(&chunk)?;
            done += chunk.len() as u64;
            if done > size {
                break;
            }
            if done * 10 / size > shown {
                shown = done * 10 / size;
                println!("  {}%", shown * 10);
            }
        }
        file.sync_all()?;
        let got: String = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
        if got != hash {
            fs::remove_file(&part)?;
            bail!("{name} did not arrive complete, or is not the expected file. Please try again.");
        }
        fs::rename(&part, dir.join(name))?;
    }
    println!("Done. Restart the bot to use it.");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_clear_lead_is_sure() {
        let r = judge(vec![(0.80, 0), (0.90, 1), (0.82, 2)]);
        assert!(r.sure && r.entries[0] == 1);
        // "I lost my ATM card" against "I forgot my password".
        let r = judge(vec![(0.908, 0), (0.878, 1), (0.80, 2)]);
        assert!(!r.sure && r.entries == [0, 1], "the third is too far behind");
        assert!(judge(vec![(0.81, 0), (0.80, 1), (0.80, 2)]).entries.is_empty());
        assert!(!judge(vec![(0.95, 0)]).sure);
        assert!(judge(Vec::new()).entries.is_empty());
    }
}
