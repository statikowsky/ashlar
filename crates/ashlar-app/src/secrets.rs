//! The Are.na token, in the password store of the system. The UI tests do not
//! touch the store: it has the user's real token.

use gpui::{App, Task};

/// Reads the token and gives it to `done`, on another thread.
pub fn read(done: impl FnOnce(Option<String>) + Send + 'static, cx: &App) {
    if cfg!(test) {
        return done(None);
    }
    store::read(done, cx);
}

pub fn write(token: String, cx: &App) -> Task<Result<(), String>> {
    if cfg!(test) {
        return Task::ready(Ok(()));
    }
    store::write(token, cx)
}

pub fn delete(cx: &App) -> Task<Result<(), String>> {
    if cfg!(test) {
        return Task::ready(Ok(()));
    }
    store::delete(cx)
}

/// macOS: the login keychain, through the `security` tool of the system. The
/// keychain ties an item to the signature of the app that made it. Ashlar has
/// no signature yet, so each new build would be another app, and macOS would
/// ask for the user's password each time. When the builds are signed, use
/// gpui's credentials here too.
#[cfg(target_os = "macos")]
mod store {
    use std::io::Write;
    use std::process::{Command, Output, Stdio};

    use gpui::{App, AppContext as _, Task};

    const SERVICE: &str = "Ashlar";
    const ACCOUNT: &str = "are.na";

    pub fn read(done: impl FnOnce(Option<String>) + Send + 'static, _: &App) {
        std::thread::spawn(move || done(find(SERVICE)));
    }

    pub fn write(token: String, cx: &App) -> Task<Result<(), String>> {
        cx.background_spawn(async move { add(SERVICE, &token) })
    }

    pub fn delete(cx: &App) -> Task<Result<(), String>> {
        cx.background_spawn(async move { remove(SERVICE) })
    }

    fn security(args: &[&str], input: &str) -> std::io::Result<Output> {
        let mut child = Command::new("/usr/bin/security")
            .args(args)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()?;
        if let Some(mut stdin) = child.stdin.take() {
            stdin.write_all(input.as_bytes())?;
        }
        child.wait_with_output()
    }

    fn find(service: &str) -> Option<String> {
        let args = ["find-generic-password", "-s", service, "-a", ACCOUNT, "-w"];
        let output = security(&args, "")
            .ok()
            .filter(|output| output.status.success())?;
        let token = String::from_utf8(output.stdout).ok()?;
        Some(token.trim_end().to_owned()).filter(|token| !token.is_empty())
    }

    /// The token goes through the standard input: every user of the computer
    /// can see the arguments of a process.
    fn add(service: &str, token: &str) -> Result<(), String> {
        if !ashlar_core::links::is_token(token) {
            return Err("the token has characters that are not permitted".into());
        }
        let command =
            format!("add-generic-password -U -s \"{service}\" -a \"{ACCOUNT}\" -w \"{token}\"\n");
        security(&["-i"], &command).map_err(|error| error.to_string())?;
        // In this mode, `security` does not report an error in its status.
        match find(service).as_deref() == Some(token) {
            true => Ok(()),
            false => Err("the keychain did not accept the token".into()),
        }
    }

    fn remove(service: &str) -> Result<(), String> {
        let args = ["delete-generic-password", "-s", service, "-a", ACCOUNT];
        security(&args, "").map_err(|error| error.to_string())?;
        match find(service) {
            None => Ok(()),
            Some(_) => Err("the keychain did not delete the token".into()),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        /// Uses the real login keychain, with an item of its own.
        /// `cargo test -p ashlar-app keychain -- --ignored`
        #[test]
        #[ignore = "uses the login keychain"]
        fn the_keychain_keeps_a_token() {
            let service = "Ashlar test";
            assert_eq!(find(service), None);
            add(service, "first-token-0123456789").unwrap();
            add(service, "second_token.0123456789=").unwrap();
            assert_eq!(find(service).as_deref(), Some("second_token.0123456789="));
            assert!(add(service, "a\" -x \"0123456789012345").is_err());
            remove(service).unwrap();
            assert_eq!(find(service), None);
        }
    }
}

/// Windows: the Credential Manager. Linux: the Secret Service.
#[cfg(not(target_os = "macos"))]
mod store {
    use gpui::{App, AppContext as _, Task};

    const URL: &str = "https://api.are.na";

    pub fn read(done: impl FnOnce(Option<String>) + Send + 'static, cx: &App) {
        let task = cx.read_credentials(URL);
        cx.background_spawn(async move {
            let found = task.await.ok().flatten();
            done(found.and_then(|(_, token)| String::from_utf8(token).ok()));
        })
        .detach();
    }

    pub fn write(token: String, cx: &App) -> Task<Result<(), String>> {
        let task = cx.write_credentials(URL, "token", token.as_bytes());
        cx.background_spawn(async move { task.await.map_err(|error| error.to_string()) })
    }

    pub fn delete(cx: &App) -> Task<Result<(), String>> {
        let task = cx.delete_credentials(URL);
        cx.background_spawn(async move { task.await.map_err(|error| error.to_string()) })
    }
}
