//! Understanding the few phrases Hamza handles itself, and making written text speakable.
use fancy_regex::{Captures, Regex};
use std::sync::LazyLock;

pub const NAME: &str = "Hamza";

// How speech recognition tends to write the name. MAYBE are ordinary words, so they need a "hey" or a "you there".
const CALL: &str = r"(?:(?:(?:kh|[htpf])?[auo]{1,2}m+[zs](?:a+h?|u+h?|oo?|eh?|a[ir]|er|el|a?th|ack|at)s?|h[au]n[zs](?:ah?|u|o)|(?:h[auo]m+|comes?)\W?z(?:ah?|uh|ay))(?!['’]s\b))";
const MAYBE: &str = r"(?:h[au]m+[zs]?|hans|hands|homes|hamsters?|hampers?|tom\W?s(?:ay)?|come\W?z(?:ach?|ap|ero))";
const HEY: &str = r"(?:hey|hay|hi|ok|okay|hello|yo)";

fn re(pattern: &str) -> Regex {
    Regex::new(&format!("(?i){pattern}")).expect("a valid pattern")
}
/// The whole text must fit.
fn whole(pattern: &str) -> Regex {
    re(&format!(r"\A(?:{pattern})\z"))
}
fn fits(r: &Regex, text: &str) -> bool {
    r.is_match(text).unwrap_or(false)
}

macro_rules! patterns {
    ($($name:ident = $make:expr;)*) => { $(static $name: LazyLock<Regex> = LazyLock::new(|| $make);)* };
}
patterns! {
    WAKE = re(&format!(r"\A\W*(?:(?:{HEY}|so|and)\W+)?(?:{CALL}|{MAYBE})\b\W*"));
    // While waiting, only these wake it: the name itself, or a sound-alike that is clearly a call.
    CALLED = re(&format!(
        r"\A\W*(?:(?:{HEY}|so)\W+)?{CALL}\b|\A\W*{HEY}\W+{MAYBE}\b|\A\W*{MAYBE}\W+(?:are )?you (?:there|up|awake|here|listening)\b"
    ));
    // The name in the middle of a longer stretch, when a video or somebody else was talking just before the user.
    CALLED_LATE = re(&format!(r"(?:[.?!,]\W*|\b{HEY}\W+)(?={CALL}\b)"));
    CALLED_LAST = re(&format!(r"\W+{CALL}\W*\z"));
    THERE = whole(r"\W*(?:(?:are )?you (?:there|up|awake|here|around|listening)|wake up|hello|hi|hey)\W*");
    OFF = whole(r"\W*(?:turn yourself off|shut yourself (?:down|off)|switch yourself off|turn off yourself)(?: please)?\W*");
    BYE = whole(&format!(r"\W*(?:good ?bye|bye|bye bye|exit|quit|stop listening)(?:\W+(?:{CALL}|for now))?\W*"));
    ENOUGH = whole(r"\W*(?:never ?mind|that'?s all|stop|stop talking|be quiet|shush|wait|hold on|okay stop|enough)\W*");
    // "Turn on the camera", "switch hand control off please". Opening the Camera app is something else, and Claude's.
    CAMERA = whole(&format!(
        r"{ASK}(?:(?:turn|switch|put)\W+(?:(?P<a>on|off|of)\W+{EYE}|{EYE}\W+(?:back )?(?P<b>on|off|of))|(?P<c>start|enable|activate|stop|disable)\W+{EYE}|{EYE}\W+(?P<d>on|off))(?:\W+(?:again|now|please|for me))*\W*"
    ));
    SENTENCE = re(r#"[.!?…]+["')]*\s+|\n+"#);
    CLAUSE = re(r"(?<=.{12})[,;:]\s|\s[–—]\s");
    YES = re(r"\A\W*yes\b");
    YES_BUT = re(r"\b(no|not|don'?t|stop|wait|cancel|never|but)\b");
    NO = re(r"\b(no|nope|nah|not|don'?t|stop|wait|cancel|never ?mind)\b");
    // If the last word is one of these, the user is probably only pausing.
    UNFINISHED = re(r"(?:\b(?:and|but|or|so|to|the|a|an|of|with|for|because|in|on|at|my|your|if|that|then|like|um+|uh+|is|are|from|about|into|called|named|which)\W*|,)\z");
    // Listener noises: the assistant should keep talking through these.
    BACKCHANNEL = whole(r"\W*(?:m+h*m*|mm+[\s-]*h+m+|uh[\s-]*huh|huh|hm+|ah+|oh+|okay|ok|yeah|right|cool|nice|wow|um+|uh+)\W*");
    ONLY_YEAH = whole(r"\W*(?:yeah\W*)?");
    LINK = re(r"https?://(?:www\.)?([^/\s]+)\S*");
    PATH = re(r#"\b[A-Za-z]:\\(?:[^\\/:*?"<>|\r\n]+\\)*(?:[^\\/:*?"<>|\r\n]*\.\w{1,5}\b|[^\\/:*?"<>|\s,]+)"#);
    EXTENSION = re(r"\.(\w{1,5})\z");
    SIGNS = re(r"[*_`#|~<>\[\]{}]+");
    SPACE = re(r"\s+");
    SWITCH = whole(&format!(
        r"{ASK}(?:switch(?:ed|es)?|changed?|swap(?:ped)?|go|moved?|used?|set)(?:\W+(?:over|back|the|your|my|yourself|to|models?|claude|cloud))*\W+{}{AFTER}", model()
    ));
    SWITCH_WHICH = whole(&format!(
        r"{ASK}(?:switch(?:ed|es)?|changed?|swap(?:ped)?)\W+(?:(?:the|your|my|to|a|another|different)\W+)*models?(?:\W+to(?:\W+\w+){{1,2}})?(?:\W+(?:please|now))*\W*"
    ));
    JUST_MODEL = whole(&format!(r"\W*(?:(?:to|use|the|claude|cloud)\W+)*{}{AFTER}", model()));
    WHICH_MODEL = whole(
        r"\W*(?:what|which)(?:'s| is)?\W+(?:(?:the|your|claude|current|ai)\W+)*model\b(?:\W+(?:are|you|is|this|using|running|on|right|now|currently|at|the|moment))*\W*"
    );
}

// Switching model is handled here, not by Claude: "switch to Opus", "use Haiku", "change your model to Sonnet and ...".
// With each name, how speech recognition tends to write it, accepted only inside a switching phrase.
const HEARD: [(&str, &str); 4] = [
    ("haiku", r"haikus?|hiku|hai ?ku|high ?(?:coo|ku)|hei[kg][uo]|haigu|haikyu|hikiyu|hiq"),
    ("sonnet", r"sonn?[aei]ts?|sunn?[ie]t(?:s|te)?"),
    ("opus", r"opust?|opa|opas|oppa|oppas|opis|opes"),
    ("fable", r"fables?|fabel|favel"),
];
const AFTER: &str = r"(?:\W*\d+|\W+(?:five|point|two|model|please|now|again|instead|for now))*(?:\W+(?:and|then)\W+(?P<rest>.+?))?\W*";
const EYE: &str = r"(?:(?:the|your|my|a)\W+)?(?:web\W?cam(?:era)?|camera|cam|(?:hand|gesture)s?\W?(?:control|tracking|mouse)s?|gestures)";
const ASK: &str = r"\W*(?:(?:please|can you|could you|will you|would you|okay|now|let'?s|i want you to|i want to|i'?d like you to)\W+)*";
fn model() -> String {
    format!("(?:(?P<name>{})|(?:default|normal|usual) model)", HEARD.map(|h| h.1).join("|"))
}

pub fn has_words(text: &str) -> bool {
    text.chars().any(|c| c.is_alphanumeric() || c == '_')
}
/// Was the assistant addressed by name?
pub fn called(text: &str) -> bool {
    fits(&CALLED, text) || (text.split_whitespace().count() <= 7 && fits(&CALLED_LAST, text))
}
/// What follows the last place where the name comes up in the middle, name included.
pub fn called_late(text: &str) -> Option<&str> {
    CALLED_LATE.find_iter(text).flatten().last().map(|m| &text[m.end()..])
}
/// The request without the name at its beginning or end.
pub fn without_name(text: &str) -> String {
    CALLED_LAST.replace_all(&WAKE.replace(text, ""), "").trim().to_string()
}
pub fn is_there(text: &str) -> bool {
    fits(&THERE, text)
}
pub fn is_off(text: &str) -> bool {
    fits(&OFF, text)
}
pub fn is_bye(text: &str) -> bool {
    fits(&BYE, text)
}
pub fn is_enough(text: &str) -> bool {
    fits(&ENOUGH, text)
}
/// A clear yes: it starts with the word, and nothing in it takes it back.
pub fn is_yes(answer: &str) -> bool {
    fits(&YES, answer) && !fits(&YES_BUT, answer)
}
pub fn is_no(answer: &str) -> bool {
    fits(&NO, answer)
}
pub fn is_unfinished(text: &str) -> bool {
    fits(&UNFINISHED, text)
}
pub fn is_backchannel(text: &str) -> bool {
    fits(&BACKCHANNEL, text)
}
pub fn is_empty_or_yeah(text: &str) -> bool {
    fits(&ONLY_YEAH, text)
}
/// Where the first complete sentence ends.
pub fn sentence_end(text: &str) -> Option<usize> {
    SENTENCE.find(text).ok().flatten().map(|m| m.end())
}
/// Where the first clause of a long sentence ends.
pub fn clause_end(text: &str) -> Option<usize> {
    CLAUSE.find(text).ok().flatten().map(|m| m.end())
}

/// Switch the camera, and with it the control by hand, on or off.
pub fn camera_command(text: &str) -> Option<bool> {
    let m = CAMERA.captures(text).ok().flatten()?;
    let word = ["a", "b", "c", "d"].iter().find_map(|n| m.name(n))?.as_str().to_lowercase();
    Some(matches!(word.as_str(), "on" | "start" | "enable" | "activate"))
}

#[derive(Debug, PartialEq)]
pub enum ModelCommand {
    /// "Which model are you using?"
    Which,
    /// "Switch model", without saying to which.
    Ask,
    /// To this one, or back to the default; and anything else that was asked for.
    Switch(Option<&'static str>, Option<String>),
}
/// `choosing`: the user has just been asked which model they want, so the name alone will do.
pub fn model_command(text: &str, choosing: bool) -> Option<ModelCommand> {
    if fits(&WHICH_MODEL, text) {
        return Some(ModelCommand::Which);
    }
    let get = |r: &Regex| -> Option<ModelCommand> {
        let m: Captures = r.captures(text).ok().flatten()?;
        let name = m.name("name").and_then(|n| HEARD.iter().find(|(_, h)| fits(&whole(h), n.as_str())).map(|h| h.0));
        Some(ModelCommand::Switch(name, m.name("rest").map(|r| r.as_str().to_string())))
    };
    if let Some(c) = get(&SWITCH).or_else(|| if choosing { get(&JUST_MODEL) } else { None }) {
        return Some(c);
    }
    fits(&SWITCH_WHICH, text).then_some(ModelCommand::Ask)
}
/// "claude-opus-5-5" or "opus" -> "Opus".
pub fn spoken_model(model: &str) -> String {
    let m = model.to_lowercase();
    match HEARD.iter().find(|(k, _)| m.contains(k)) {
        Some((k, _)) => k[..1].to_uppercase() + &k[1..],
        None => model.to_string(),
    }
}

/// Turn written text into something that sounds right aloud.
pub fn speakable(text: &str) -> String {
    let text = LINK.replace_all(text, "$1");
    let text = PATH.replace_all(&text, |m: &Captures| {
        let whole = m.get(0).map_or("", |x| x.as_str()).trim_end_matches(['\\', '.', ' ']);
        let parts: Vec<&str> = whole.split('\\').filter(|p| !p.is_empty()).collect();
        let name = EXTENSION.replace(parts.last().copied().unwrap_or(""), " dot $1").into_owned();
        let place = if parts.len() > 2 { format!(" in the {} folder", parts[parts.len() - 2]) } else { String::new() };
        format!("{name}{place} on drive {}", whole[..1].to_uppercase())
    });
    let text = SIGNS.replace_all(&text, " ").replace('&', " and ");
    SPACE.replace_all(&text, " ").trim().to_string()
}
/// Cut after every full stop, question mark or exclamation mark that is followed by a space.
pub fn sentences(text: &str) -> Vec<&str> {
    let (mut out, mut start, mut before) = (vec![], 0, ' ');
    for (i, c) in text.char_indices() {
        if c.is_whitespace() && matches!(before, '.' | '!' | '?') {
            out.push(text[start..i].trim());
            start = i;
        }
        before = c;
    }
    out.push(text[start..].trim());
    out.retain(|s| has_words(s));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_on_and_off() {
        let on = ["Turn on the camera.", "turn the camera on please", "Can you switch on hand control?", "Camera on.", "Start gesture control.",
                  "Okay, turn your webcam back on now."];
        let off = ["Turn off the camera.", "Turn the camera off.", "Please switch hand tracking off.", "Stop hand control.", "camera off", "Turn of the camera."];
        let other = ["Open the camera.", "Turn off the lights.", "Turn on the camera and take a picture.", "Turn yourself off.", "What camera do I have?"];
        on.iter().for_each(|t| assert_eq!(camera_command(t), Some(true), "{t}"));
        off.iter().for_each(|t| assert_eq!(camera_command(t), Some(false), "{t}"));
        other.iter().for_each(|t| assert_eq!(camera_command(t), None, "{t}"));
    }

    /// Every phrase in the fixture was first put to the Python version; the answers must be the same.
    #[test]
    fn same_answers_as_the_python_version() {
        let all: Vec<serde_json::Value> = serde_json::from_str(include_str!("../tests/phrases.json")).unwrap();
        assert!(all.len() > 200);
        let mut wrong = vec![];
        for x in &all {
            let t = x["text"].as_str().unwrap();
            let command = |choosing| match model_command(t, choosing) {
                None => serde_json::Value::Null,
                Some(ModelCommand::Which) => "which".into(),
                Some(ModelCommand::Ask) => "ask".into(),
                Some(ModelCommand::Switch(m, rest)) => serde_json::json!([m.unwrap_or("default"), rest]),
            };
            let now = serde_json::json!({
                "text": t, "called": called(t), "late": called_late(t), "bare": without_name(t), "there": is_there(t),
                "off": is_off(t), "bye": is_bye(t), "enough": is_enough(t), "yes": is_yes(t), "no": is_no(t),
                "unfinished": is_unfinished(t), "back": is_backchannel(t), "yeah": is_empty_or_yeah(t),
                "model": command(false), "choosing": command(true), "speakable": speakable(t),
                "sentence": sentence_end(t).map(|n| t[..n].chars().count()), "clause": clause_end(t).map(|n| t[..n].chars().count()),
                "sentences": sentences(t),
            });
            for (k, v) in x.as_object().unwrap() {
                if now[k] != *v {
                    wrong.push(format!("{t:?} {k}: python {v}, rust {}", now[k]));
                }
            }
        }
        assert!(wrong.is_empty(), "{} differ:\n{}", wrong.len(), wrong.join("\n"));
    }
}
