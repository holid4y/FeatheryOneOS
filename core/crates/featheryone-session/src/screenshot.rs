use std::path::PathBuf;
use std::process::{Command, ExitStatus, Stdio};

fn exit_code(status: &ExitStatus) -> u8 {
    status
        .code()
        .and_then(|c| u8::try_from(c).ok())
        .unwrap_or(1)
}

pub struct Screenshot {
    pub slurp: PathBuf,
    pub grim: PathBuf,
    pub swappy: PathBuf,
}

impl Default for Screenshot {
    fn default() -> Self {
        Self {
            slurp: "slurp".into(),
            grim: "grim".into(),
            swappy: "swappy".into(),
        }
    }
}

pub fn run(tool: &Screenshot, files: &[String]) -> u8 {
    if !files.is_empty() {
        return match Command::new(&tool.swappy)
            .arg("-f")
            .args(files)
            .stdin(Stdio::null())
            .status()
        {
            Ok(status) => exit_code(&status),

            Err(_) => 127,
        };
    }

    let selection = Command::new(&tool.slurp)
        .stdin(Stdio::null())
        .output()
        .map(|out| {
            String::from_utf8_lossy(&out.stdout)
                .trim_end_matches('\n')
                .to_string()
        })
        .unwrap_or_default();
    let mut grim = Command::new(&tool.grim)
        .args(["-g", &selection, "-"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn();
    let grim_stdout = match grim.as_mut() {
        Ok(child) => child.stdout.take(),
        Err(_) => None,
    };
    let stdin = grim_stdout.map(Stdio::from).unwrap_or(Stdio::null());
    let swappy = Command::new(&tool.swappy)
        .args(["-f", "-"])
        .stdin(stdin)
        .status();
    if let Ok(mut child) = grim {
        let _ = child.wait();
    }
    match swappy {
        Ok(status) => exit_code(&status),
        Err(_) => 127,
    }
}
