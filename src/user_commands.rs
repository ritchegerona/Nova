//! User-defined slash commands loaded from `.opencode/commands/*.md`.
//!
//! Pure, dependency-free logic: frontmatter is parsed manually as `key:
//! value` lines between `---` delimiters, and shell blocks run through
//! `sh -c` on a blocking thread. No behavior change to existing code paths
//! unless the app wires `UserCommands::expand` into `App::submit`.

use std::fs;
use std::io;
use std::path::Path;

/// One user-defined command, loaded from a `.opencode/commands/<name>.md` file.
#[derive(Debug, Clone)]
pub struct UserCommand {
    /// File stem, e.g. "review". Invoked as `/review <args>`.
    pub name: String,
    /// Frontmatter `description`, else empty.
    pub description: String,
    /// Frontmatter `agent` (reserved: parsed + asserted, not acted on yet).
    pub agent: Option<String>,
    /// Frontmatter `model` (reserved).
    pub model: Option<String>,
    /// Frontmatter `subagent` (reserved).
    pub subagent: bool,
    /// Markdown body after the frontmatter (or the whole file when there is
    /// no frontmatter). Contains `$ARGUMENTS`, `$1`..`$N`, and optional
    /// `!`cmd`` shell blocks.
    pub template: String,
}

/// A collection of user commands loaded from a directory.
#[derive(Debug, Clone, Default)]
pub struct UserCommands {
    commands: Vec<UserCommand>,
}

impl UserCommands {
    /// Load `*.md` files from `dir`. Missing/empty dir -> empty (not an
    /// error). Malformed frontmatter is treated leniently: the whole file
    /// becomes the template with empty frontmatter fields.
    pub fn load(dir: &Path) -> io::Result<Self> {
        let mut commands: Vec<UserCommand> = Vec::new();
        let Ok(entries) = fs::read_dir(dir) else {
            return Ok(Self { commands });
        };
        let mut paths: Vec<_> = entries
            .filter_map(|e| e.ok())
            .filter(|e| e.path().extension().is_some_and(|ext| ext == "md"))
            .map(|e| e.path())
            .collect();
        paths.sort();
        for path in paths {
            if let Some(command) = UserCommand::load_file(&path) {
                commands.push(command);
            }
        }
        Ok(Self { commands })
    }

    /// Command names for matching in `submit()`.
    pub fn names(&self) -> Vec<&str> {
        self.commands.iter().map(|c| c.name.as_str()).collect()
    }

    /// Expand `template` for `name` with `args`:
    /// - `$ARGUMENTS` -> the raw argument string exactly as entered.
    /// - `$1`..`$N` -> positionals (quote-grouped; missing -> empty;
    ///   highest `$N` consumes the remainder).
    /// - `` !`cmd` `` shell blocks -> run via `sh -c`, stdout inserted
    ///   before the template output; command failure -> `Err`.
    ///
    /// Returns the final prompt string, or `Err("unknown command")` when
    /// `name` is not known.
    pub fn expand(&self, name: &str, args: &str, cwd: &Path) -> Result<String, String> {
        let command = self
            .commands
            .iter()
            .find(|c| c.name == name)
            .ok_or_else(|| "unknown command".to_string())?;
        let positionals = split_args(args);
        // Highest $N referenced in the template consumes the remainder of the
        // positionals (OpenCode semantics).
        let highest = highest_positional(&command.template);
        let mut out = String::new();
        let mut chars = command.template.chars().peekable();
        while let Some(ch) = chars.next() {
            // Shell block: `` !`cmd` `` -> run via `sh -c`, insert stdout
            // before the rest of the template. Command failure -> Err.
            if ch == '!' {
                if chars.peek().is_some_and(|&c| c == '`') {
                    chars.next(); // consume opening backtick
                    let mut cmd = String::new();
                    while let Some(&c) = chars.peek() {
                        if c == '`' {
                            chars.next(); // consume closing backtick
                            break;
                        }
                        cmd.push(c);
                        chars.next();
                    }
                    let output = run_shell(&cmd, cwd)?;
                    // Strip trailing newline(s) so a shell command's own line
                    // ending doesn't double up with the template's line ending.
                    out.push_str(output.trim_end_matches('\n'));
                    continue;
                }
                out.push('!');
                continue;
            }
            if ch != '$' {
                out.push(ch);
                continue;
            }
            // Peek the next char to decide `$ARGUMENTS` vs `$N`.
            let next = match chars.peek() {
                Some(&c) => c,
                None => {
                    out.push('$');
                    break;
                }
            };
            if next == 'A' {
                chars.next(); // consume 'A'
                let mut word = String::from("A");
                while let Some(&c) = chars.peek() {
                    match c {
                        'R' | 'G' | 'U' | 'M' | 'E' | 'N' | 'T' | 'S' => {
                            word.push(c);
                            chars.next();
                        }
                        _ => break,
                    }
                }
                if word == "ARGUMENTS" {
                    out.push_str(args);
                } else {
                    out.push('$');
                    out.push_str(&word);
                }
            } else if next.is_ascii_digit() {
                chars.next(); // consume first digit
                let mut digits = String::from(next);
                while let Some(&c) = chars.peek() {
                    if c.is_ascii_digit() {
                        digits.push(c);
                        chars.next();
                    } else {
                        break;
                    }
                }
                let index: usize = digits.parse().unwrap_or(0);
                if index == 0 {
                    out.push('$');
                    out.push_str(&digits);
                } else {
                    let pos = index - 1;
                    if pos < positionals.len() {
                        let is_highest = Some(index) == highest;
                        if is_highest {
                            // Highest numbered positional consumes the
                            // remainder: join all remaining args with spaces.
                            out.push_str(&positionals[pos..].join(" "));
                        } else {
                            out.push_str(&positionals[pos]);
                        }
                    }
                    // Missing positions expand to empty string.
                }
            } else {
                chars.next(); // consume the char after $
                out.push('$');
                out.push(next);
            }
        }
        Ok(out)
    }

    /// Find a command by name, if present.
    pub fn get(&self, name: &str) -> Option<&UserCommand> {
        self.commands.iter().find(|c| c.name == name)
    }
}

impl UserCommand {
    /// Parse one `.md` file into a `UserCommand`. Returns `None` if the file
    /// cannot be read.
    fn load_file(path: &Path) -> Option<Self> {
        let content = fs::read_to_string(path).ok()?;
        let name = path
            .file_stem()?
            .to_string_lossy()
            .trim_end_matches(".md")
            .to_string();
        let (frontmatter, template) = parse_frontmatter(&content);
        let (description, agent, model, subagent) = parse_frontmatter_fields(&frontmatter);
        Some(Self {
            name,
            description,
            agent,
            model,
            subagent,
            template: template.trim_end().to_string() + "\n",
        })
    }
}

/// Split `text` into frontmatter (between leading `---` delimiters) and the
/// template body. A missing or malformed frontmatter block yields an empty
/// frontmatter and the whole content as the template (lenient).
fn parse_frontmatter(content: &str) -> (String, String) {
    let mut lines = content.lines();
    // Frontmatter only counts when the very first line is `---`.
    if lines.next().is_none_or(|l| l.trim() == "---") {
        let mut front = String::new();
        let mut body_started = false;
        let mut body_lines: Vec<&str> = Vec::new();
        for line in lines {
            if !body_started && line.trim() == "---" {
                body_started = true;
                continue;
            }
            if body_started {
                body_lines.push(line);
            } else {
                front.push_str(line);
                front.push('\n');
            }
        }
        if body_started {
            return (front, body_lines.join("\n"));
        }
        // Opening `---` with no closing delimiter: malformed -> whole file.
    }
    (String::new(), content.to_string())
}

/// Parse `key: value` frontmatter lines into known fields. Unknown keys are
/// ignored; values are trimmed of surrounding whitespace and quotes.
fn parse_frontmatter_fields(frontmatter: &str) -> (String, Option<String>, Option<String>, bool) {
    let mut description = String::new();
    let mut agent = None;
    let mut model = None;
    let mut subagent = false;
    for line in frontmatter.lines() {
        let Some((key, value)) = line.split_once(':') else {
            continue;
        };
        let key = key.trim();
        let mut value = value.trim();
        // Strip surrounding matching quotes.
        if (value.starts_with('"') && value.ends_with('"'))
            || (value.starts_with('\'') && value.ends_with('\''))
        {
            value = &value[1..value.len() - 1];
        }
        match key {
            "description" => description = value.to_string(),
            "agent" => agent = Some(value.to_string()),
            "model" => model = Some(value.to_string()),
            "subagent" => subagent = value.eq_ignore_ascii_case("true"),
            _ => {}
        }
    }
    (description, agent, model, subagent)
}

/// Split `args` into positionals, grouping single/double-quoted words.
/// Whitespace separates tokens unless inside quotes.
fn split_args(args: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let mut current: Vec<char> = Vec::new();
    let mut quote: Option<char> = None;
    for ch in args.chars() {
        match quote {
            Some(q) => {
                if ch == q {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            None => match ch {
                '"' | '\'' => quote = Some(ch),
                c if c.is_whitespace() => {
                    if !current.is_empty() {
                        out.push(current.iter().collect());
                        current.clear();
                    }
                }
                c => current.push(c),
            },
        }
    }
    if !current.is_empty() {
        out.push(current.iter().collect());
    }
    out
}

/// numbered positional consumes the remainder of the argument list.
fn highest_positional(template: &str) -> Option<usize> {
    let mut highest: Option<usize> = None;
    let mut chars = template.chars().peekable();
    while let Some(ch) = chars.next() {
        if ch != '$' {
            continue;
        }
        let Some(&next) = chars.peek() else {
            continue;
        };
        if !next.is_ascii_digit() {
            continue;
        }
        chars.next(); // consume digit
        let mut digits = String::from(next);
        while let Some(&c) = chars.peek() {
            if c.is_ascii_digit() {
                digits.push(c);
                chars.next();
            } else {
                break;
            }
        }
        if let Ok(n) = digits.parse::<usize>() {
            if n > 0 && highest.is_none_or(|h| n > h) {
                highest = Some(n);
            }
        }
    }
    highest
}

/// Run a shell command via `sh -c` with `cwd` as the working directory,
/// capturing stdout. Command failure returns `Err`.
fn run_shell(cmd: &str, cwd: &Path) -> Result<String, String> {
    let output = std::process::Command::new("sh")
        .arg("-c")
        .arg(cmd)
        .current_dir(cwd)
        .output()
        .map_err(|e| format!("shell command failed to start: {e}"))?;
    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        return Err(format!(
            "shell command exited with status {}: {}",
            output.status,
            stderr.trim()
        ));
    }
    Ok(String::from_utf8_lossy(&output.stdout).to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn write_cmd(dir: &Path, name: &str, content: &str) {
        fs::create_dir_all(dir).ok();
        let path = dir.join(format!("{name}.md"));
        fs::write(&path, content).ok();
    }

    #[test]
    fn frontmatter_parse_populates_description_and_template() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test1");
        write_cmd(
            &dir,
            "review",
            "---\ndescription: Review code for bugs\n---\nReview $ARGUMENTS for bugs.\n",
        );
        let cmds = UserCommands::load(&dir).unwrap();
        let c = cmds.get("review").unwrap();
        assert_eq!(c.description, "Review code for bugs");
        assert_eq!(c.template, "Review $ARGUMENTS for bugs.\n");
    }

    #[test]
    fn whole_file_fallback_when_no_frontmatter() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test2");
        write_cmd(&dir, "plain", "just a prompt with $ARGUMENTS\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let c = cmds.get("plain").unwrap();
        assert_eq!(c.description, "");
        assert_eq!(c.template, "just a prompt with $ARGUMENTS\n");
        assert_eq!(c.agent, None);
        assert_eq!(c.model, None);
        assert!(!c.subagent);
    }

    #[test]
    fn malformed_frontmatter_is_lenient() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test3");
        write_cmd(&dir, "bad", "---\nno colon here\n---\nbody\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let c = cmds.get("bad").unwrap();
        // No valid `key: value` line -> empty frontmatter fields, body after
        // the (malformed) block becomes the template.
        assert_eq!(c.description, "");
        assert_eq!(c.template, "body\n");
    }

    #[test]
    fn arguments_expansion() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test4");
        write_cmd(&dir, "echo", "Args: $ARGUMENTS\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let expanded = cmds.expand("echo", "hello world", Path::new(".")).unwrap();
        assert_eq!(expanded, "Args: hello world\n");
    }

    #[test]
    fn positional_expansion_with_quoted_args() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test5");
        write_cmd(&dir, "two", "first=$1 second=$2\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let expanded = cmds
            .expand("two", "alpha \"beta gamma\" delta", Path::new("."))
            .unwrap();
        // $1=alpha, $2="beta gamma" (quoted), $2 is highest so consumes
        // the remainder "beta gamma delta".
        assert_eq!(expanded, "first=alpha second=beta gamma delta\n");
    }

    #[test]
    fn missing_positionals_expand_to_empty() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test6");
        write_cmd(&dir, "two", "first=$1 second=$2\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let expanded = cmds.expand("two", "only", Path::new(".")).unwrap();
        assert_eq!(expanded, "first=only second=\n");
    }

    #[test]
    fn unknown_command_returns_err() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test7");
        write_cmd(&dir, "review", "body\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let err = cmds.expand("nope", "x", Path::new(".")).unwrap_err();
        assert_eq!(err, "unknown command");
    }

    #[test]
    fn missing_dir_is_empty_no_error() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test_nonexistent");
        let cmds = UserCommands::load(&dir).unwrap();
        assert!(cmds.names().is_empty());
    }

    #[test]
    fn shell_block_inserts_stdout() {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target")
            .join("uc_test8");
        write_cmd(&dir, "shell", "Output: !`echo hi`\n");
        let cmds = UserCommands::load(&dir).unwrap();
        let expanded = cmds.expand("shell", "", Path::new(".")).unwrap();
        assert_eq!(expanded, "Output: hi\n");
    }
}
