//! Offline guide. Use the same names, aliases and profiles as the installer.
//! Reading the guide does not invoke a driver, open a vault or send a test request.
use super::{chosen, ALL, BALANCED_IDS};
use crate::{emit_error, out_line, print_json, Style};
use serde::Serialize;
use std::{io, process::ExitCode};

#[derive(Serialize)]
struct Entry {
    id: &'static str,
    name: &'static str,
    balanced: bool,
    purpose: &'static str,
    example: &'static str,
    setup: &'static str,
}

fn entry(id: &'static str, name: &'static str) -> Result<Entry, String> {
    let (purpose, example, setup) = match id {
        "browser" => (
            "Open and interact with sites that need a browser.",
            "Check how my homepage looks on a small screen.",
            "The optional browser and driver download separately. Sites see your visits and anything you submit.",
        ),
        "search" => (
            "Find current sources across the web.",
            "Find release notes for this library and link to the original.",
            "Choose a search service in Settings. It receives your query and may charge for use.",
        ),
        "searxng" => (
            "Run your own search service for Eva.",
            "Find the official guide to making a website accessible.",
            "Needs Docker. The service runs here and sends searches to other search engines.",
        ),
        "firecrawl" => (
            "Turn a public web page into readable text locally.",
            "Extract the installation steps from this web page.",
            "Cargo builds the optional reader here. It contacts the site you choose.",
        ),
        "reading" => (
            "Read a public page when you already have its address.",
            "Summarize this article and link to its sources.",
            "Page reading is built in. The website sees the request. The model can receive the page text.",
        ),
        "documents" => (
            "Read documents, spreadsheets, slides and notebooks.",
            "Compare the totals in the two attached reports.",
            "Some formats work out of the box. PDF text uses pdftotext. Extracted text can reach the model.",
        ),
        "pictures" => (
            "Show a screenshot or image to a model that can see it.",
            "Which labels are cut off in this screenshot?",
            "Image conversion uses a local utility. Crop private details before sending an image to a model.",
        ),
        "visuals" => (
            "Make PNG charts, schedules, drawings and PDF documents.",
            "Make a chart of daily hours and a printable PDF for the week.",
            "Built in. Rendering runs locally. Other agents can connect with eva mcp visuals.",
        ),
        "image-generation" => (
            "Generate a new image from a description using the selected image model.",
            "Create a photograph of a tiny origami sailboat floating on a blue saucer.",
            "Choose an image provider in Models. Prompts go to that provider and use its quota or billing. To share with other programs, enable MCP there and use eva mcp serve or eva mcp visuals --images.",
        ),
        "video" => (
            "Inspect a recording by time or trim a clip.",
            "Where in this recording does the error first appear?",
            "Video tools use FFmpeg. Selected frames and text can go to the model.",
        ),
        "code-search" => (
            "Find where a name or message appears in a project.",
            "Where is the welcome message defined?",
            "Search is built in. Matches from local files can become part of the model request.",
        ),
        "memory" => (
            "Keep useful details between conversations.",
            "Remember that I prefer weekly summaries as bullet points.",
            "Needs the full Eva app running. Review saved notes with /memory. Notes can be sent with later requests.",
        ),
        "skills" => (
            "Reuse written instructions for a familiar task.",
            "Use the review skill to check this change.",
            "Add a starter kit or project skill. Review its instructions before letting an agent use them.",
        ),
        "mcp" => (
            "Connect tools and accounts to Eva.",
            "List my open tickets and group them by priority.",
            "Choose a connection in Tools. Some need a sign-in. Services receive tool inputs and may change data.",
        ),
        "sculta" => (
            "Build and check a 3D model, then render a preview.",
            "Make a model of a small desk organizer.",
            "The optional engine runs locally. Use eva sculta spec to see the scene format.",
        ),
        "computer-use" => (
            "Let an agent work in an app through the screen.",
            "Show me which settings window is open.",
            "Needs a desktop helper and system permissions. Screenshots can reach the model. Close private windows first.",
        ),
        "voice" => (
            "Dictate a message and review it before sending.",
            "Speak a draft, check the text and edit it before sending.",
            "Requires microphone access and speech recognition on the computer running Eva. A model download may be needed.",
        ),
        _ => return Err(format!("There is no guide for {name}.")),
    };
    Ok(Entry {
        id,
        name,
        balanced: BALANCED_IDS.contains(&id),
        purpose,
        example,
        setup,
    })
}

fn entries(names: &[String]) -> Result<Vec<Entry>, String> {
    let ids = chosen(names)?;
    ALL.iter()
        .filter(|(id, ..)| names.is_empty() || ids.contains(id))
        .map(|&(id, name, _)| entry(id, name))
        .collect()
}

pub(super) fn show(names: &[String], json: bool, style: &Style) -> io::Result<ExitCode> {
    let guide = match entries(names) {
        Ok(guide) => guide,
        Err(reason) => return emit_error(&reason, json, 1),
    };
    if json {
        return print_json(&serde_json::json!({ "guide": guide }));
    }
    out_line("Batteries are tools Eva can use. Some are built in. Others need setup.")?;
    if names.is_empty() {
        for item in guide {
            out_line(&format!("  {:<14}  {}", item.id, item.purpose))?;
        }
        out_line("For an example and setup details, run eva batteries show followed by a name.")?;
    } else {
        for item in guide {
            out_line("")?;
            let group = if item.balanced { " · in Balanced" } else { "" };
            out_line(&format!(
                "{}  {}{}",
                style.accent(item.name),
                item.id,
                group
            ))?;
            out_line(item.purpose)?;
            out_line(&format!("  Example   {}", item.example))?;
            out_line(&format!("  Setup     {}", item.setup))?;
        }
    }
    out_line("Run eva batteries to check this computer. The try command can contact services.")?;
    Ok(ExitCode::SUCCESS)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn offline_guide_covers_each_battery_and_the_same_balanced_profile() {
        let all = entries(&[]).unwrap();
        assert_eq!(all.len(), ALL.len());
        for item in all {
            assert!(!item.example.is_empty() && !item.setup.is_empty() && !item.purpose.is_empty());
            assert_eq!(item.balanced, BALANCED_IDS.contains(&item.id));
        }
        let set = entries(&["balanced".into(), "pdf".into()]).unwrap();
        assert_eq!(set.len(), BALANCED_IDS.len());
        assert!(set.iter().all(|e| e.balanced));
        assert_eq!(entries(&["PDF".into()]).unwrap()[0].id, "documents");
        assert!(entries(&["unknown".into()]).is_err());
    }
}
