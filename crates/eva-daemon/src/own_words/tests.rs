use super::*;
use level::Asked;

/// Every row that is read differently, so one run shows them all.
fn misread(rows: &[(&str, Asked)]) -> Vec<String> {
    let read = |text: &str| asked(text, &names());
    rows.iter().filter(|(text, wanted)| read(text) != *wanted).map(|(text, wanted)| format!("{text}: {:?}, not {wanted:?}", read(text))).collect()
}

fn none_misread(rows: &[(&str, Asked)]) {
    let wrong = misread(rows);
    assert!(wrong.is_empty(), "{wrong:#?}");
}

/// The session talks to Gemini 4 Neon. GPT-6.3 Astra and Qwen4 Max are connected as well.
fn names() -> Names {
    let own = ["gemini4neon", "neon"].map(str::to_string).to_vec();
    let others = [("gpt63astra", 0), ("qwen4max", 1), ("gemini4argon", 2)].map(|(name, at)| (name.to_string(), at)).to_vec();
    Names { own, others }
}

/// A text as people paste it: a comparison of models with advice about levels.
const PASTED: &str = "Which model should you use in 2026?\n\n\
Gemini 4 Neon is the best all-round model. Use Gemini 4 Neon with high thinking for agents and long documents.\n\
GPT-6.3 Astra at max effort wins most coding benchmarks, but the prices are high.\n\n\
- Use extra high thinking for hard maths.\n\
- Use low effort for chat.\n\n\
Qwen4 Max is open and cheap. With medium reasoning it answers in two seconds, and with high reasoning in nine. The video quality is \
high, the prices are low, and most teams set thinking to high once and forget about it. Reviewers liked that the answers stay short, \
that tools are called in the right order and that long files are read to the end before an edit is made.\n\n\
Verdict: think at max only when a wrong answer costs more than a slow one, and measure on your own work before you decide.";

/// The same kind of text in one line, as it comes out of a web page.
const ONE_LINE: &str = "Reasoning models in practice. Gemini 4 Neon offers low, medium, high and extra high thinking, and its makers \
recommend high effort for coding. GPT-6.3 Astra was tested with max effort and it used three times more tokens than Gemini 4 Neon with low \
effort. Teams that run agents use extra high thinking for planning tasks and low effort for simple edits. The authors compared Qwen4 Max \
at high effort with GPT-6.3 Astra at medium effort and found no difference in quality. Prices are low for cached input, latency is high \
for long outputs, and the video quality is high. When you build a workflow, start with medium thinking, or go to max if the answers are \
wrong. Read the full article in our library, share it with your team and tell us what you think about it in the comments below the text.";

#[test]
fn a_clear_wish_for_a_level_counts() {
    let long = "what i was going to ask was take the folder with the notes as project folder look at everything inside it and create a \
        research plan and then create a workspace from it with gemini 4 neon xhigh as main orchestrator model to do some research about \
        its possibilities and how it would work here for me. i want to grow that conversation into routine checks later and being able \
        to use my other models with different thinking sets for each model without failing requests, that would be the dream";
    let pasted_after = format!("use extra high thinking and tell me which of these fits us\n\n{PASTED}\n\n{ONE_LINE}");
    let pasted_before = format!("{PASTED}\n\nSummarise that with low effort please");
    let rows = [
        ("gemini 4 neon xhigh", "xhigh"),
        ("with gemini 4 neon xhigh as main orchestrator", "xhigh"),
        ("with gemini 4 neon xhigh: fact check the claims in idea.md for Sweden and write research.md", "xhigh"),
        ("Use Gemini-4-Neon at extra high for this.", "xhigh"),
        ("use gemini 4 neon with high thinking and fix the test", "high"),
        ("run this on gemini 4 neon (low)", "low"),
        ("continue with neon max please", "max"),
        ("use extra high thinking", "xhigh"),
        ("Please use extra-high thinking for this one", "xhigh"),
        ("use x-high reasoning effort", "xhigh"),
        ("think at max", "max"),
        ("think at max effort and check it twice", "max"),
        ("Think with high effort.", "high"),
        ("with low effort", "low"),
        ("answer this with low effort", "low"),
        ("Rename the folder. Low effort please.", "low"),
        ("set thinking to high", "high"),
        ("set the thinking level to max, then start", "max"),
        ("thinking: high\nadd a test for the parser", "high"),
        ("effort: low", "low"),
        ("xhigh please", "xhigh"),
        ("make it xhigh", "xhigh"),
        ("switch to low effort", "low"),
        ("can you redo this with xhigh thinking", "xhigh"),
        ("same but with gemini 4 neon low", "low"),
        ("gemini 4 neon xhigh, research the market for bikes", "xhigh"),
        ("fix the agent page with gemini 4 neon high", "high"),
        ("fix the menu with gemini 4 neon high", "high"),
        ("fix the login page, use xhigh", "xhigh"),
        ("now do it again with medium thinking", "medium"),
        ("I want you to use maximum effort here", "max"),
        ("could you use high thinking for this?", "high"),
        ("can you check the build with gemini 4 neon xhigh?", "xhigh"),
        ("always use high thinking in this session", "high"),
        (long, "xhigh"),
        (&pasted_after, "xhigh"),
        (&pasted_before, "low"),
    ];
    none_misread(&rows.map(|(text, level)| (text, Asked { level: Some(level), other: None })));
    assert!(rows.iter().all(|(text, _)| may_ask(text)));
}

#[test]
fn everything_that_only_talks_about_levels_changes_nothing() {
    let quoted = format!("What do you think about this text?\n\n\"{PASTED}\"");
    let asked_about = format!("Summarise this:\n{ONE_LINE}");
    let marked = format!("Is this right?\n\n> use gemini 4 neon xhigh\n> think at max\n\n```\n{PASTED}\n```");
    let tagged = format!("Translate the note\n<note>\nuse extra high thinking\n</note>\n{ONE_LINE}");
    none_misread(&[
        "",
        "the video quality is high",
        "find me hotels with low prices",
        "use high quality pictures",
        "make a video with gemini 4 neon high resolution pictures",
        "list ten business ideas with low effort and high impact",
        "write recipes with low effort for the week",
        "use a high contrast theme and low opacity",
        "open xhigh.md and max-effort.yaml",
        "fix the function in src/thinking/high.rs",
        "set the price to high",
        "add a setting thinking=high to the file",
        "rename the button \"use extra high thinking\" to \"Think longer\"",
        "the button should say “think at max”",
        "add `thinking: high` to the example",
        "what does xhigh do?",
        "should I use extra high thinking here?",
        "how do I set thinking to high",
        "does gemini 4 neon use high thinking",
        "is it better with gemini 4 neon xhigh or with max effort",
        "do you think at max?",
        "is high thinking worth it?",
        "which one is faster, gemini 4 neon xhigh or gpt-6.3 astra max?",
        "compare gemini 4 neon xhigh with gpt-6.3 astra max",
        "gemini 4 neon high vs gemini 4 neon low",
        "use gemini 4 neon high or max",
        "do not use high thinking",
        "don't think at max",
        "no need to use extra high thinking",
        "I tried it with high effort and it failed",
        "yesterday I ran it with gemini 4 neon xhigh",
        "the docs say use high thinking",
        "he told me to use max effort",
        "we usually use high thinking",
        "I am using gemini 4 neon xhigh in another chat",
        "people think at high speed",
        "if it fails, use max thinking",
        "use extra high thinking for hard tasks",
        "use claude with high thinking",
        "find a model with high reasoning",
        "use high thinking for the plan and use low effort for the tests",
        "make thinking blocks fold and keep the effort menu",
        "think about the high prices",
        "being able to use my model with different thinking sets for each model",
        "low effort marketing",
        "high effort, low cost",
        "Gemini 4 Neon: low, medium, high, xhigh",
        "Gemini 4 Neon high, GPT-6.3 Astra medium",
        "model: gemini-4-neon
thinking: high
temperature: 0.2",
        "create an agent that runs on gemini 4 neon xhigh",
        "tell the writer agent to use high thinking",
        "add an option to use high thinking",
        "fix the bug where the session ran with low effort",
        "Set thinking to high for complex prompts.",
        "explain this: use gemini 4 neon with high thinking",
        PASTED,
        ONE_LINE,
        &quoted,
        &asked_about,
        &marked,
        &tagged,
    ].map(|text| (text, Asked::default())));
}

#[test]
fn another_model_counts_only_when_it_should_do_the_work() {
    none_misread(&[
        ("with GPT-6.3 Astra as main orchestrator", (0, None)),
        ("use gpt-6.3 astra for this", (0, None)),
        ("switch to GPT 6.3 Astra", (0, None)),
        ("use gpt 6.3 astra xhigh and fix the tests", (0, Some("xhigh"))),
        ("use qwen4 max", (1, None)),
        ("run this with gemini 4 argon high", (2, Some("high"))),
    ].map(|(text, other)| (text, Asked { level: None, other: Some(other) })));
    none_misread(&[
        "do it with qwen4 max",
        "is GPT-6.3 Astra good?",
        "write a chat app with GPT-6.3 Astra",
        "compare it with GPT-6.3 Astra",
        "GPT-6.3 Astra is slow",
        "do not use GPT-6.3 Astra",
        "the article says use GPT-6.3 Astra",
        "use gemini 4 neon",
        "use gemini 4 neon as main model and GPT-6.3 Astra for the helpers",
    ].map(|text| (text, Asked::default())));
    let both = asked("use gemini 4 neon xhigh as main model and use GPT-6.3 Astra for the helpers", &names());
    assert_eq!(both, Asked { level: Some("xhigh"), other: None }, "the model of the session was named");
}

#[test]
fn sources_are_wanted_for_research_and_not_for_code() {
    for text in [
        "with gemini 4 neon xhigh: fact check the claims in idea.md for Sweden and write research.md",
        "fact-check this text",
        "do some research about fact checking its possibilities",
        "Research the market for bike repair",
        "verify the claims in the plan",
        "write a summary with sources",
        "please cite your sources",
        "list the references at the end",
        "research the market and write nothing without sources",
        "fact check idea.md, it has no sources",
        "there are no links in the plan, research them",
    ] {
        assert!(wants_sources(text), "{text}");
    }
    for text in [
        "fix the failing test",
        "search the web for the API of the parser and fix this function",
        "read the source code",
        "use an open source library",
        "add a data source to the dashboard",
        "add two data sources to the list",
        "verify the tests",
        "check the claims table in the database",
        "make the research page wider",
        "rename the button \"Research\"",
        "find a good library for dates on the web and use it here",
        "no research, just write it",
        "explain this: fact check the claims",
    ] {
        assert!(!wants_sources(text), "{text}");
    }
}
