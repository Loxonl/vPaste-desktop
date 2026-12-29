//! Names of Windows apps for the ignored-app setting. Only pure logic lives here, so that
//! it is tested on every system. The capture path and the app picker both use these names.
use std::path::{Path, PathBuf};

/// Parts of the Windows shell that own visible windows but are not apps to choose.
const SHELL_HOSTS: [&str; 9] = [
    "applicationframehost",
    "lockapp",
    "searchapp",
    "searchhost",
    "searchui",
    "shellexperiencehost",
    "shellhost",
    "startmenuexperiencehost",
    "textinputhost",
];

pub(crate) fn clean_app_source(name: &str) -> String {
    Path::new(name)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or(name)
        .trim()
        .trim_end_matches(".exe")
        .to_string()
}

/// The name that a copy from this executable is recorded under.
pub(crate) fn source_name_for_exe(exe: &Path) -> Option<String> {
    let path = exe.to_str()?;
    let file = path.rsplit(['\\', '/']).next()?;
    let name = clean_app_source(Path::new(file).file_stem()?.to_str()?);
    (!name.is_empty()).then_some(name)
}

pub(crate) fn is_vpaste_app_source(name: &str) -> bool {
    name.eq_ignore_ascii_case("vpaste")
}

/// Windows can report the same executable in another case, depending on how it was started.
fn match_key(name: &str) -> String {
    let mut name = name.trim();
    if let Some(at) = name.len().checked_sub(4) {
        if name.as_bytes()[at..].eq_ignore_ascii_case(b".exe") {
            name = name[..at].trim_end();
        }
    }
    name.to_lowercase()
}

pub(crate) fn ignores_app(ignored: &[String], source: &str) -> bool {
    let source = match_key(source);
    !source.is_empty() && ignored.iter().any(|name| match_key(name) == source)
}

/// One entry per app name, sorted for the list. Leaves out vPaste and the shell.
pub(crate) fn running_sources(
    executables: impl IntoIterator<Item = PathBuf>,
) -> Vec<(String, PathBuf)> {
    let mut sources: Vec<_> = executables
        .into_iter()
        .filter_map(|exe| {
            let name = source_name_for_exe(&exe)?;
            let key = match_key(&name);
            (!is_vpaste_app_source(&name) && !SHELL_HOSTS.contains(&key.as_str()))
                .then_some((key, name, exe))
        })
        .collect();
    sources.sort();
    sources.dedup_by(|a, b| a.0 == b.0);
    sources
        .into_iter()
        .map(|(_, name, exe)| (name, exe))
        .collect()
}

pub(crate) fn is_executable_file_name(path: &str) -> bool {
    path.rsplit(['\\', '/'])
        .next()
        .and_then(|name| name.rsplit_once('.'))
        .is_some_and(|(stem, extension)| !stem.is_empty() && extension.eq_ignore_ascii_case("exe"))
}

/// Canonical Windows paths start with `\\?\`, which process paths do not.
pub(crate) fn without_verbatim_prefix(path: &str) -> String {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{share}");
    }
    path.strip_prefix(r"\\?\").unwrap_or(path).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn name(path: &str) -> Option<String> {
        source_name_for_exe(Path::new(path))
    }

    #[test]
    fn an_app_has_one_name_for_captures_and_for_both_pickers() {
        assert_eq!(
            name(r"C:\Program Files\1Password\app\8\1Password.exe").as_deref(),
            Some("1Password")
        );
        assert_eq!(
            name(r"D:\工具\微信 WeChat.exe").as_deref(),
            Some("微信 WeChat")
        );
        assert_eq!(
            name(r"\\server\share\KeePass.EXE").as_deref(),
            Some("KeePass")
        );
        assert_eq!(name("C:/Apps/chrome.exe").as_deref(), Some("chrome"));
        assert_eq!(name(""), None);
        assert_eq!(name(r"C:\Apps\"), None);
    }

    #[test]
    fn matching_ignores_case_spaces_and_the_file_extension() {
        let ignored = [" KeePass.exe ".to_string(), "微信".into(), String::new()];
        for source in ["KeePass", "keepass", "KEEPASS.EXE", "微信"] {
            assert!(ignores_app(&ignored, source), "{source}");
        }
        for source in ["", " ", "KeePassXC", "Kee", ".exe", "chrome"] {
            assert!(!ignores_app(&ignored, source), "{source}");
        }
        assert!(!ignores_app(&[], "KeePass"));
    }

    #[test]
    fn running_apps_are_unique_sorted_and_without_the_shell() {
        let executables = [
            r"C:\Program Files\Zed\Zed.exe",
            r"C:\Program Files\Google\Chrome\chrome.exe",
            r"C:\Users\a\AppData\Chrome.EXE",
            r"C:\Windows\explorer.exe",
            r"C:\Windows\SystemApps\TextInputHost.exe",
            r"C:\Windows\SystemApps\ShellExperienceHost.exe",
            r"C:\Windows\System32\ApplicationFrameHost.exe",
            r"C:\Program Files\vPaste\vPaste.exe",
            r"C:\Program Files\1Password\1Password.exe",
        ]
        .map(PathBuf::from);
        let names: Vec<_> = running_sources(executables)
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert_eq!(names.len(), 4);
        assert_eq!(names[0], "1Password");
        assert!(names[1].eq_ignore_ascii_case("chrome"));
        assert_eq!(names[2..], ["explorer", "Zed"]);
    }

    #[test]
    fn only_an_exe_can_be_chosen() {
        for path in [r"C:\Apps\KeePass.exe", "C:/Apps/KeePass.EXE"] {
            assert!(is_executable_file_name(path), "{path}");
        }
        for path in [
            "",
            r"C:\Apps\KeePass",
            r"C:\Apps\KeePass.lnk",
            r"C:\Apps.exe\readme",
            r"C:\Apps\.exe",
        ] {
            assert!(!is_executable_file_name(path), "{path}");
        }
    }

    #[test]
    fn a_canonical_path_reads_like_a_process_path() {
        for (path, expected) in [
            (r"\\?\C:\Apps\KeePass.exe", r"C:\Apps\KeePass.exe"),
            (r"\\?\UNC\server\apps\a.exe", r"\\server\apps\a.exe"),
            (r"C:\Apps\KeePass.exe", r"C:\Apps\KeePass.exe"),
        ] {
            assert_eq!(without_verbatim_prefix(path), expected);
        }
    }
}
