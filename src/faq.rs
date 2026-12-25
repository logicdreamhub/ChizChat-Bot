//! Answers from the company's own FAQ file, on this computer and word for word as written.

use std::{collections::HashMap, fs, path::Path};

use anyhow::{Context, Result, bail};
use tracing::info;

use crate::meaning::{self, Meaning};

/// Sure enough to send the answer.
const ANSWER: f32 = 0.7;
/// The runner-up has to be this far behind; otherwise we ask which one they meant.
const MARGIN: f32 = 0.1;
/// Close enough to offer as "did you mean".
const SUGGEST: f32 = 0.4;
const MAX_SUGGESTIONS: usize = 3;
/// Words found only in an answer point to the topic, but never prove it is the right answer.
const IN_ANSWER: f32 = 0.6;
/// Politeness, not topics: an entry with one of these wordings is never offered as a choice.
const SMALL_TALK: [&str; 18] = [
    "hi", "hello", "hey", "good morning", "good afternoon", "good evening", "kumusta", "kamusta", "magandang umaga",
    "magandang hapon", "magandang gabi", "thanks", "thank you", "salamat", "ok", "okay", "bye", "goodbye",
];
/// Words that say little about the topic, English and Tagalog.
const COMMON: &str = " a an and any are at be can could do does for from have how i if in is it me my of on or our \
    please the there this to we what when where which who will with would you your u ur pls \
    ako ang ano anong ba bang kailan kami kayo ko lang may mayroon meron mga mo na nang ng ni nila nyo ninyo \
    o pa paano para po pong pwede puwede sa saan si siya yung ";
const COMMON_WEIGHT: f32 = 0.15;

pub struct Entry {
    /// The first is the one shown; the others are different wordings of it.
    questions: Vec<String>,
    pub answer: String,
}

/// What was found, and why, for the log.
pub struct Match {
    pub found: Found,
    pub why: String,
}

impl Entry {
    pub fn is_small_talk(&self) -> bool {
        self.questions.iter().any(|q| SMALL_TALK.contains(&words(q).join(" ").as_str()))
    }

    pub fn question(&self) -> &str {
        &self.questions[0]
    }
}

pub struct Faq {
    pub entries: Vec<Entry>,
    /// In how many entries a word is asked about: rare words say more.
    seen_in: HashMap<String, usize>,
    /// Without the model only words are compared.
    meaning: Option<Meaning>,
}

#[derive(Debug, PartialEq)]
pub enum Found {
    Answer(usize),
    /// The same meaning in other words. Shown with its question, so that a mistake is easy to see.
    Likely(usize),
    /// Best first.
    Suggest(Vec<usize>),
    Nothing,
}

impl Faq {
    /// Reads and checks the FAQ file, without the meaning model.
    pub fn read(path: &Path) -> Result<Self> {
        let text = fs::read_to_string(path).with_context(|| format!("cannot read the FAQ file {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("in {}", path.display()))
    }

    /// `model` is the folder `get-model` fills.
    pub fn load(path: &Path, model: &Path) -> Result<Self> {
        let mut faq = Self::read(path)?;
        if meaning::is_installed(model) {
            let questions = faq.entries.iter().enumerate()
                .flat_map(|(i, e)| e.questions.iter().map(move |q| (i, q.as_str())));
            faq.meaning = Some(Meaning::load(model, questions).context("cannot load the FAQ model")?);
        } else {
            info!("the FAQ compares words only; run `chizchat-bot get-model` once so that it also understands other wordings");
        }
        Ok(faq)
    }

    /// `## Question` lines followed by the answer. Several in a row share one answer.
    pub fn parse(text: &str) -> Result<Self> {
        let mut entries: Vec<Entry> = Vec::new();
        for (n, line) in text.lines().enumerate() {
            if let Some(q) = line.strip_prefix("## ") {
                let q = q.trim().to_string();
                if words(&q).is_empty() {
                    bail!("line {}: a question without words", n + 1);
                }
                match entries.last_mut() {
                    Some(e) if e.answer.trim().is_empty() => e.questions.push(q),
                    _ => entries.push(Entry { questions: vec![q], answer: String::new() }),
                }
            } else if let Some(e) = entries.last_mut() {
                e.answer += line;
                e.answer.push('\n');
            }
        }
        let mut asked = HashMap::new();
        for e in &mut entries {
            e.answer = e.answer.trim().to_string();
            if e.answer.is_empty() {
                bail!("no answer under {:?}", e.question());
            }
            for q in &e.questions {
                if let Some(other) = asked.insert(words(q), e.question().to_string()) {
                    bail!("asked twice: {q:?} and {other:?}");
                }
            }
        }
        if entries.is_empty() {
            bail!("no questions: write each one on a line that starts with \"## \", and its answer below");
        }
        let mut seen_in = HashMap::new();
        for e in &entries {
            let mut all: Vec<_> = e.questions.iter().flat_map(|q| words(q)).collect();
            all.sort();
            all.dedup();
            for w in all {
                *seen_in.entry(w).or_default() += 1;
            }
        }
        Ok(Self { entries, seen_in, meaning: None })
    }

    pub fn find(&self, message: &str) -> Match {
        let by_words = self.find_by_words(message);
        let (Some(meaning), false) = (&self.meaning, matches!(by_words, Found::Answer(_)) || words(message).is_empty()) else {
            return self.explain(by_words, "by words");
        };
        let ranked = meaning.rank(message);
        if ranked.sure {
            return self.explain(Found::Likely(ranked.entries[0]), &ranked.why);
        }
        // Closest to "thank you" and the like, but not that: there is no topic to offer.
        if ranked.entries.first().is_some_and(|i| self.entries[*i].is_small_talk()) {
            return self.explain(Found::Nothing, &format!("{}, closest to small talk", ranked.why));
        }
        // The model puts the right one first more often than words do.
        let mut list = ranked.entries;
        list.retain(|i| !self.entries[*i].is_small_talk());
        list.truncate(MAX_SUGGESTIONS);
        if let Found::Suggest(more) = by_words {
            // Keep room for the best match by words.
            if !list.contains(&more[0]) {
                list.truncate(MAX_SUGGESTIONS - 1);
            }
            for i in more {
                if list.len() < MAX_SUGGESTIONS && !list.contains(&i) {
                    list.push(i);
                }
            }
        }
        self.explain(if list.is_empty() { Found::Nothing } else { Found::Suggest(list) }, &ranked.why)
    }

    /// Names the questions, never what the customer wrote: that belongs in the history only.
    fn explain(&self, found: Found, why: &str) -> Match {
        let name = |i: &usize| format!("{:?}", self.entries[*i].question());
        let what = match &found {
            Found::Answer(i) => format!("answered {}", name(i)),
            Found::Likely(i) => format!("answered {} by meaning", name(i)),
            Found::Suggest(list) => format!("offered {}", list.iter().map(name).collect::<Vec<_>>().join(", ")),
            Found::Nothing => "found nothing".into(),
        };
        Match { found, why: format!("{what} ({why})") }
    }

    fn find_by_words(&self, message: &str) -> Found {
        let message = words(message);
        if message.is_empty() {
            return Found::Nothing;
        }
        let mut scores: Vec<(f32, usize)> = self.entries.iter().enumerate()
            .map(|(i, e)| (self.score(&message, e), i)).collect();
        scores.sort_by(|a, b| b.0.total_cmp(&a.0));
        let second = scores.get(1).map_or(0.0, |s| s.0);
        // Exactly the same words is certain, however close another question is.
        // One word, such as "delivery", is a topic more than a question.
        let vague = message.iter().filter(|w| !is_common(w)).count() < 2 && second >= SUGGEST;
        if scores[0].0 > 0.999 || scores[0].0 >= ANSWER && scores[0].0 - second >= MARGIN && !vague {
            return Found::Answer(scores[0].1);
        }
        let close: Vec<_> = scores.iter().take(MAX_SUGGESTIONS).filter(|s| s.0 >= SUGGEST)
            .map(|s| s.1).filter(|i| !self.entries[*i].is_small_talk()).collect();
        if close.is_empty() { Found::Nothing } else { Found::Suggest(close) }
    }

    /// 0 to 1.
    fn score(&self, message: &[String], entry: &Entry) -> f32 {
        let total: f32 = message.iter().map(|w| self.weight(w)).sum();
        let asked = entry.questions.iter().map(|q| {
            let q = words(q);
            let shared: f32 = message.iter().map(|w| self.weight(w) * best(w, &q)).sum::<f32>()
                + q.iter().map(|w| self.weight(w) * best(w, message)).sum::<f32>();
            shared / (total + q.iter().map(|w| self.weight(w)).sum::<f32>())
        }).fold(0.0, f32::max);
        let mut all = words(&entry.answer);
        all.extend(entry.questions.iter().flat_map(|q| words(q)));
        // Common words are in every answer, so they count for nothing here.
        let topic: Vec<_> = message.iter().filter(|w| !is_common(w)).collect();
        let told = topic.iter().map(|w| best(w, &all)).sum::<f32>() / topic.len().max(1) as f32;
        asked.max(told * IN_ANSWER)
    }

    fn weight(&self, word: &str) -> f32 {
        if is_common(word) {
            return COMMON_WEIGHT;
        }
        let n = self.seen_in.get(word).copied().unwrap_or(1).max(1);
        (1.0 + self.entries.len() as f32 / n as f32).ln()
    }
}

fn is_common(word: &str) -> bool {
    COMMON.contains(&format!(" {word} "))
}

fn words(text: &str) -> Vec<String> {
    text.to_lowercase().replace(['\'', '’'], "").split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty()).map(Into::into).collect()
}

fn best(word: &str, others: &[String]) -> f32 {
    others.iter().map(|o| alike(word, o)).fold(0.0, f32::max)
}

/// The same word, another form of it ("deliver", "delivery"), or a typing mistake.
fn alike(a: &str, b: &str) -> f32 {
    if a == b {
        return 1.0;
    }
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let (short, long) = (a.len().min(b.len()), a.len().max(b.len()));
    // Numbers and short words are different words when they differ at all.
    if short < 4 || a.iter().chain(&b).any(|c| c.is_numeric()) {
        return 0.0;
    }
    let start = a.iter().zip(&b).take_while(|(x, y)| x == y).count();
    if start == short && long - short <= 3 {
        return 0.9;
    }
    let allowed = if short >= 8 { 2 } else { 1 };
    if short >= 5 && long - short <= allowed && distance(&a, &b) <= allowed { 0.85 } else { 0.0 }
}

/// Letters to change, add, remove or swap.
fn distance(a: &[char], b: &[char]) -> usize {
    let mut d = vec![vec![0; b.len() + 1]; a.len() + 1];
    for i in 0..=a.len() {
        for j in 0..=b.len() {
            d[i][j] = if i == 0 || j == 0 { i + j } else {
                let mut n = (d[i - 1][j] + 1).min(d[i][j - 1] + 1).min(d[i - 1][j - 1] + (a[i - 1] != b[j - 1]) as usize);
                if i > 1 && j > 1 && a[i - 1] == b[j - 2] && a[i - 2] == b[j - 1] {
                    n = n.min(d[i - 2][j - 2] + 1);
                }
                n
            };
        }
    }
    d[a.len()][b.len()]
}

#[cfg(test)]
mod tests {
    use super::*;

    const FAQ: &str = "# Our FAQ\n\n## What time do you open?\n## Anong oras kayo bukas?\nWe open at 9 AM.\nEvery day.\n\n\
        ## What time do you close?\nWe close at 6 PM.\n\n## Do you deliver?\nYes, in Metro Manila and Cebu.\n\n\
        ## How much is the delivery fee?\nP100.\n\n## How do I pay?\nCash or GCash.\n";

    fn ask(q: &str) -> String {
        let f = Faq::parse(FAQ).unwrap();
        match f.find(q).found {
            Found::Answer(i) | Found::Likely(i) => f.entries[i].answer.lines().next().unwrap().into(),
            Found::Suggest(list) => format!("? {}", f.entries[list[0]].question()),
            Found::Nothing => "-".into(),
        }
    }

    #[test]
    fn finds_the_answer() {
        assert_eq!(ask("what time do you open"), "We open at 9 AM.");
        assert_eq!(ask("WHAT TIME DO YOU CLOSE???"), "We close at 6 PM.");
        assert_eq!(ask("anong oras po kayo bukas"), "We open at 9 AM.");
        assert_eq!(ask("do you delivr?"), "Yes, in Metro Manila and Cebu.");
        assert_eq!(ask("how much delivery fee"), "P100.");
    }

    #[test]
    fn asks_when_unsure_and_stays_silent_when_lost() {
        assert_eq!(ask("gcash"), "? How do I pay?");
        assert!(ask("delivery").starts_with("? "));
        assert!(ask("time").starts_with("? What time"));
        for q in ["do you sell laptops", "I want to complain about my order", "can you do it", "👍", "asdf"] {
            assert_eq!(ask(q), "-", "{q}");
        }
    }

    #[test]
    fn keeps_the_answer_as_written() {
        let f = Faq::parse(FAQ).unwrap();
        assert_eq!(f.entries.len(), 5);
        assert_eq!(f.entries[0].answer, "We open at 9 AM.\nEvery day.");
        assert_eq!(f.entries[0].question(), "What time do you open?");
    }

    #[test]
    fn the_template_works() {
        let f = Faq::parse(include_str!("../template/faq.md")).unwrap();
        for (q, a) in [("hello po", "Hello!"), ("salamat", "You're"), ("nagdedeliver po ba kayo", "Yes, within"), ("what are your opening hours", "We are open")] {
            assert!(matches!(f.find(q).found, Found::Answer(i) if f.entries[i].answer.starts_with(a)), "{q}: {}", f.find(q).why);
        }
        assert_eq!(f.find("can I get a refund").found, Found::Nothing);
        assert_eq!(f.entries.iter().filter(|e| e.is_small_talk()).count(), 2);
        let f = Faq::parse("## Thank you\nx\n## Thank you gift cards\ny").unwrap();
        assert_eq!(f.find("thank you gift").found, Found::Answer(1));
        let why = f.find("very secret thank you card").why;
        assert!(!why.contains("secret"), "{why}");
    }

    #[test]
    fn explains_mistakes() {
        for (text, why) in [("hello", "no questions"), ("## A?\n", "no answer"), ("## A?\nx\n## a\ny", "twice"), ("## ?\nx", "without words")] {
            let e = Faq::parse(text).err().unwrap().to_string();
            assert!(e.contains(why), "{e}");
        }
    }
}
