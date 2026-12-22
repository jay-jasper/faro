use zed_extension_api::{self as zed, settings::LspSettings, LanguageServerId, Result};

struct FaroExtension;

impl zed::Extension for FaroExtension {
    fn new() -> Self {
        Self
    }

    fn language_server_command(
        &mut self,
        language_server_id: &LanguageServerId,
        worktree: &zed::Worktree,
    ) -> Result<zed::Command> {
        let binary_settings = LspSettings::for_worktree(language_server_id.as_ref(), worktree)
            .ok()
            .and_then(|s| s.binary);

        let args = binary_settings
            .as_ref()
            .and_then(|b| b.arguments.clone())
            .unwrap_or_else(|| vec!["lsp".to_string()]);

        if let Some(path) = binary_settings.and_then(|b| b.path) {
            return Ok(zed::Command {
                command: path,
                args,
                env: worktree.shell_env(),
            });
        }

        if let Some(path) = worktree.which("faroc") {
            return Ok(zed::Command {
                command: path,
                args,
                env: worktree.shell_env(),
            });
        }

        // Fallback: check repo-local build/faroc or common install locations via shell_env HOME
        let env = worktree.shell_env();
        let home = env
            .iter()
            .find(|(k, _)| k == "HOME")
            .map(|(_, v)| v.clone());

        let fallback = if let Some(h) = home {
            format!("{h}/.local/bin/faroc")
        } else {
            "/usr/local/bin/faroc".to_string()
        };

        Ok(zed::Command {
            command: fallback,
            args,
            env,
        })
    }
}

zed::register_extension!(FaroExtension);
