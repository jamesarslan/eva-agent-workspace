//! A scoped stdio endpoint for programs that only need the renderer, and
//! the terminal's local copy of an attachment. Neither accepts a path.
use super::*;
use eva_harness::{Tool, ToolKind, ToolOutput};
use eva_mcp::visuals::{definition, reply, NAME, PURPOSE};

struct Visuals(Option<PathBuf>);

impl McpServerHandler for Visuals {
    fn server_info(&self) -> ServerInfo {
        ServerInfo {
            name: "eva-visuals".into(),
            version: Some(env!("CARGO_PKG_VERSION").into()),
        }
    }

    fn supports_resources(&self) -> bool {
        false
    }

    fn instructions(&self) -> Option<String> {
        Some(PURPOSE.into())
    }

    fn list_tools(&self) -> BoxFuture<'_, Result<Vec<McpToolDef>, McpServerError>> {
        let mut tools = vec![definition()];
        if self
            .0
            .as_ref()
            .is_some_and(|p| eva_images::enabled(p, eva_images::Audience::Mcp))
        {
            tools.push(eva_mcp::visuals::image_definition());
        }
        Box::pin(std::future::ready(Ok(tools)))
    }

    fn call_tool(
        &self,
        name: String,
        args: Value,
    ) -> BoxFuture<'_, Result<ServerToolResult, McpServerError>> {
        if let (eva_images::NAME, Some(data)) = (name.as_str(), self.0.as_deref()) {
            return Box::pin(std::future::ready(Ok(eva_mcp::visuals::image_reply(
                data, &args,
            ))));
        }
        Box::pin(std::future::ready(if name == NAME {
            Ok(reply(&args))
        } else {
            Err(McpServerError::method_not_found(
                "This tool is unavailable on the visual server.",
            ))
        }))
    }
}

pub(super) fn serve(images: bool) -> io::Result<ExitCode> {
    serve_stdio(
        &Visuals(images.then(eva_data_dir)),
        io::stdin().lock(),
        io::stdout().lock(),
    )
    .map_err(io::Error::other)?;
    Ok(ExitCode::SUCCESS)
}

pub(crate) struct Terminal(pub(crate) PathBuf);

pub(crate) struct Image(pub(crate) Terminal);

impl Tool for Image {
    fn name(&self) -> &str {
        eva_images::NAME
    }
    fn description(&self) -> &str {
        eva_images::GUIDE
    }
    fn parameters_schema(&self) -> Value {
        eva_images::schema()
    }
    fn kind(&self) -> ToolKind {
        ToolKind::Command
    }
    fn summarize(&self, _: &Value) -> String {
        "Generate one image with the selected provider".into()
    }
    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if let Some(hook) = ctx.secret_hook {
            let input = args.to_string();
            if hook.scrub_output(&input) != input {
                return ToolOutput::err("Leave secrets out of the image description.");
            }
        }
        let terminal = &self.0;
        match eva_images::generate(&terminal.0, eva_images::Audience::Native, &args, ctx.cancel) {
            Ok(file) => terminal.output(file, ctx),
            Err(reason) => ToolOutput::err(reason),
        }
    }
}

impl Terminal {
    fn attach(&self, file: &eva_visuals::Rendered) -> io::Result<PathBuf> {
        // A fresh directory for each answer. No project edits, no overwrites.
        let parent = self.0.join("visuals");
        std::fs::create_dir_all(&parent)?;
        if !parent.symlink_metadata()?.is_dir() {
            return Err(io::Error::other(
                "The attachment folder must be a directory.",
            ));
        }
        let mut builder = tempfile::Builder::new();
        builder.prefix("reply-");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(std::fs::Permissions::from_mode(0o700));
        }
        let dir = builder.tempdir_in(parent)?;
        let path = dir.path().join(file.filename);
        let mut output = std::fs::OpenOptions::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            output.mode(0o600);
        }
        output
            .write(true)
            .create_new(true)
            .open(&path)?
            .write_all(&file.bytes)?;
        Ok(dir.keep().join(file.filename))
    }
}

impl Tool for Terminal {
    fn name(&self) -> &str {
        NAME
    }
    fn description(&self) -> &str {
        eva_visuals::GUIDE
    }
    fn parameters_schema(&self) -> Value {
        eva_visuals::schema()
    }
    fn kind(&self) -> ToolKind {
        ToolKind::ReadOnly
    }
    fn summarize(&self, _: &Value) -> String {
        "Make a chart, picture or PDF".into()
    }

    fn run(&self, args: Value, ctx: &ToolContext<'_>) -> ToolOutput {
        if let Some(hook) = ctx.secret_hook {
            let input = args.to_string();
            if hook.scrub_output(&input) != input {
                return ToolOutput::err("Leave secrets out of the attachment.");
            }
        }
        let file = match eva_visuals::render(&args) {
            Ok(file) => file,
            Err(reason) => return ToolOutput::err(reason),
        };
        self.output(file, ctx)
    }
}

impl Terminal {
    fn output(&self, file: eva_visuals::Rendered, ctx: &ToolContext<'_>) -> ToolOutput {
        if ctx.cancel.load(std::sync::atomic::Ordering::Relaxed) {
            return ToolOutput::err("This reply was stopped.");
        }
        match self.attach(&file) {
            Ok(path) => ToolOutput::ok(
                format!(
                    "Created {}. Give the user this path. Nothing was sent.",
                    path.display()
                ),
                format!("Created {}", file.filename),
            ),
            Err(_) => ToolOutput::err("Eva could not save the attachment."),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn visual_server_has_no_workspace_or_plugin_proxy() {
        let tools = eva_mcp::block_on(Visuals(None).list_tools()).unwrap();
        assert_eq!(tools.len(), 1);
        assert_eq!(tools[0].name, NAME);
        for name in [
            "eva_plugin_call",
            "eva_send_file",
            "eva_memory_search",
            eva_images::NAME,
        ] {
            assert!(eva_mcp::block_on(Visuals(None).call_tool(name.into(), json!({}))).is_err());
        }
    }

    #[test]
    fn terminal_visuals_keep_both_revisions_outside_the_project() {
        let data = tempfile::tempdir().unwrap();
        let project = tempfile::tempdir().unwrap();
        let workspace = Workspace::new(project.path()).unwrap();
        let cancel = AtomicBool::new(false);
        let ctx = ToolContext::new(&workspace, &cancel);
        let tool = Terminal(data.path().into());
        for title in ["Plan", "Revision"] {
            let output = tool.run(json!({"kind":"pdf","title":title,"text":"Two days."}), &ctx);
            assert!(!output.is_error && output.content.contains("document.pdf"));
        }
        assert_eq!(
            std::fs::read_dir(data.path().join("visuals"))
                .unwrap()
                .count(),
            2
        );
        assert_eq!(std::fs::read_dir(project.path()).unwrap().count(), 0);
        #[cfg(unix)]
        {
            use std::os::unix::fs::{symlink, PermissionsExt};
            for entry in std::fs::read_dir(data.path().join("visuals")).unwrap() {
                let dir = entry.unwrap().path();
                for path in [&dir, &dir.join("document.pdf")] {
                    assert_eq!(path.metadata().unwrap().permissions().mode() & 0o077, 0);
                }
            }
            let other = tempfile::tempdir().unwrap();
            symlink(project.path(), other.path().join("visuals")).unwrap();
            assert!(
                Terminal(other.path().into())
                    .run(json!({"kind":"pdf","title":"Plan","text":"Test"}), &ctx)
                    .is_error
            );
            assert_eq!(std::fs::read_dir(project.path()).unwrap().count(), 0);
        }
    }
}
