//! Parsing of `pm path` and `dumpsys package` output, ported from the
//! corresponding awk/sed/jq pipeline in `uraam-api.sh`.
//!
//! Every parser is a whitelist: a field that does not match its grammar is
//! dropped, never escaped into the JSON as free text.

/// Validated absolute APK paths, in device order.
pub fn parse_apk_paths(raw: &str) -> Vec<String> {
    // Bash reads lines with `IFS= read -r`, which keeps a trailing CR. Do not
    // use str::lines(): it would silently strip CRLF.
    raw.split('\n')
        .filter_map(|line| {
            let path = line.strip_prefix("package:")?;
            if !valid_apk_path(path) {
                return None;
            }
            if path.contains("/./")
                || path.contains("/../")
                || path.ends_with("/.")
                || path.ends_with("/..")
            {
                return None;
            }
            Some(path.to_owned())
        })
        .collect()
}

/// `^(/[A-Za-z0-9._~+=,@%-]+)+$`
pub(crate) fn valid_apk_path(path: &str) -> bool {
    let mut parts = path.split('/');
    if parts.next() != Some("") {
        return false;
    }
    let mut any = false;
    for part in parts {
        if part.is_empty() {
            return false;
        }
        if !part.bytes().all(|byte| {
            byte.is_ascii_alphanumeric()
                || matches!(
                    byte,
                    b'.' | b'_' | b'~' | b'+' | b'=' | b',' | b'@' | b'%' | b'-'
                )
        }) {
            return false;
        }
        any = true;
    }
    any
}

/// `codePath=` from a package dump.
///
/// The package record keeps a code path even after the APK is deleted, so the
/// caller must validate the path grammar and check that it exists on device
/// before treating it as available code.
pub fn parse_code_path(dump: &str) -> Option<String> {
    dump.lines()
        .find_map(|line| line.trim().strip_prefix("codePath="))
        .map(str::trim)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
}

/// First `versionName=` capture. An empty capture is returned as `Some("")`
/// and becomes `null` in the API payload.
pub fn parse_version_name(dump: &str) -> Option<String> {
    for line in dump.lines() {
        if let Some(position) = line.rfind("versionName=") {
            let rest = &line[position + "versionName=".len()..];
            let value = rest
                .split(|c: char| c.is_ascii_whitespace())
                .next()
                .unwrap_or("");
            return Some(value.to_owned());
        }
    }
    None
}

/// First `versionCode=<digits>` capture, skipping non-numeric occurrences.
pub fn parse_version_code(dump: &str) -> Option<String> {
    for line in dump.lines() {
        let mut search = line;
        let mut offset = 0;
        while let Some(position) = search.rfind("versionCode=") {
            let absolute = offset + position;
            let rest = &line[absolute + "versionCode=".len()..];
            if rest.as_bytes().first().is_some_and(u8::is_ascii_digit) {
                return Some(rest.chars().take_while(char::is_ascii_digit).collect());
            }
            search = &line[..absolute];
            offset = 0;
        }
    }
    None
}

/// Requested permissions: `None` when the section is absent, `Some(vec)` when
/// it exists (possibly empty).
pub fn parse_requested_permissions(dump: &str) -> Option<Vec<String>> {
    let mut in_section = false;
    let mut found = false;
    let mut permissions = Vec::new();
    for line in dump.lines() {
        if trim_ascii(line) == "requested permissions:" {
            in_section = true;
            found = true;
            continue;
        }
        if in_section && trim_ascii(line).is_empty() {
            break;
        }
        if in_section {
            let value = trim_ascii(line);
            if is_permission_id(value) {
                permissions.push(value.to_owned());
            }
        }
    }
    if found { Some(permissions) } else { None }
}

/// `^[A-Za-z0-9_]+([.][A-Za-z0-9_]+)+$`
fn is_permission_id(value: &str) -> bool {
    let segments: Vec<&str> = value.split('.').collect();
    segments.len() >= 2
        && segments.iter().all(|segment| {
            !segment.is_empty()
                && segment
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_')
        })
}

/// Which dumpsys section to extract.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ComponentSection {
    Activities,
    Services,
    Receivers,
    Providers,
}

impl ComponentSection {
    pub fn header(self) -> &'static str {
        match self {
            ComponentSection::Activities => "Activities:",
            ComponentSection::Services => "Services:",
            ComponentSection::Receivers => "Receivers:",
            ComponentSection::Providers => "Providers:",
        }
    }

    const ALL: [ComponentSection; 4] = [
        ComponentSection::Activities,
        ComponentSection::Services,
        ComponentSection::Receivers,
        ComponentSection::Providers,
    ];
}

/// Components for one section: `None` when the section header is absent,
/// `Some(sorted unique entries)` otherwise.
pub fn parse_component_section(
    dump: &str,
    package: &str,
    wanted: ComponentSection,
) -> Option<Vec<String>> {
    let mut in_section = false;
    let mut found = false;
    let mut entries = Vec::new();
    let prefix = format!("{package}/");
    for raw in dump.lines() {
        let line = trim_ascii(raw);
        if let Some(section) = ComponentSection::ALL
            .iter()
            .find(|section| section.header() == line)
        {
            in_section = *section == wanted;
            if in_section {
                found = true;
            }
            continue;
        }
        if !in_section {
            continue;
        }
        let candidate = line.split_ascii_whitespace().next().unwrap_or("");
        if let Some(class_name) = candidate.strip_prefix(&prefix)
            && valid_class_name(class_name)
        {
            entries.push(candidate.to_owned());
        }
    }
    if !found {
        return None;
    }
    entries.sort();
    entries.dedup();
    Some(entries)
}

/// `^\.?[A-Za-z_$][A-Za-z0-9_$]*(\.[A-Za-z_$][A-Za-z0-9_$]*)*$`
fn valid_class_name(value: &str) -> bool {
    let value = value.strip_prefix('.').unwrap_or(value);
    if value.is_empty() {
        return false;
    }
    value.split('.').all(|segment| {
        let mut chars = segment.chars();
        match chars.next() {
            Some(first) if first.is_ascii_alphabetic() || first == '_' || first == '$' => {}
            _ => return false,
        }
        chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '$')
    })
}

fn trim_ascii(value: &str) -> &str {
    value.trim_matches(|c: char| c.is_ascii_whitespace())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_keep_only_package_absolute_whitelisted_entries() {
        let raw = "/tmp/raw.apk\nrelative.apk\npackage:relative.apk\npackage:/data/app/../escape.apk\npackage:/data/app/space name.apk\npackage:/data/app/~~abc/com.example.alpha/base.apk\n";
        assert_eq!(
            parse_apk_paths(raw),
            vec!["/data/app/~~abc/com.example.alpha/base.apk"]
        );
    }

    #[test]
    fn split_paths_keep_order_and_duplicates() {
        let raw = "package:/data/app/x/base.apk\npackage:/data/app/x/split.apk\npackage:/data/app/x/base.apk\n";
        assert_eq!(
            parse_apk_paths(raw),
            vec![
                "/data/app/x/base.apk",
                "/data/app/x/split.apk",
                "/data/app/x/base.apk"
            ]
        );
    }

    #[test]
    fn crlf_and_dot_segments_are_rejected() {
        for raw in [
            "package:/data/app/x/base.apk\r\n",
            "package:/data/app/./x.apk\n",
            "package:/data/app/x/.\n",
            "package:/data/app/x/..\n",
            "package:/data//x.apk\n",
            "package:/data/app/é.apk\n",
            "package:\n",
        ] {
            assert!(parse_apk_paths(raw).is_empty(), "{raw:?}");
        }
    }

    #[test]
    fn version_name_uses_the_first_matching_line() {
        let dump = "  versionName=1.2.3\n  versionName=ignored\n";
        assert_eq!(parse_version_name(dump), Some("1.2.3".to_owned()));
        assert_eq!(parse_version_name("versionName=\n"), Some(String::new()));
        assert_eq!(parse_version_name("nothing\n"), None);
    }

    #[test]
    fn version_name_uses_the_last_occurrence_on_a_line_like_sed() {
        assert_eq!(
            parse_version_name("versionName=a versionName=b\n"),
            Some("b".to_owned())
        );
    }

    #[test]
    fn version_code_requires_digits() {
        assert_eq!(
            parse_version_code("versionCode=42 minSdk=23\n"),
            Some("42".to_owned())
        );
        assert_eq!(
            parse_version_code("versionCode=x versionCode=7\n"),
            Some("7".to_owned())
        );
        assert_eq!(parse_version_code("versionCode=x\n"), None);
        assert_eq!(parse_version_code("versionCode=\n"), None);
    }

    #[test]
    fn permissions_distinguish_absent_from_empty() {
        let absent = "Package [x]:\n  versionName=1\n";
        assert_eq!(parse_requested_permissions(absent), None);

        let empty = "requested permissions:\n\n  install permissions:\n";
        assert_eq!(parse_requested_permissions(empty), Some(vec![]));

        let present = "    requested permissions:\n      android.permission.INTERNET\n      android.permission.CAMERA\n      not a permission\n    install permissions:\n      android.permission.INTERNET: granted=true\n";
        assert_eq!(
            parse_requested_permissions(present),
            Some(vec![
                "android.permission.INTERNET".to_owned(),
                "android.permission.CAMERA".to_owned()
            ])
        );
    }

    #[test]
    fn permissions_section_stops_at_a_blank_line() {
        let dump = "requested permissions:\n  android.permission.A\n\n  android.permission.B\n";
        assert_eq!(
            parse_requested_permissions(dump),
            Some(vec!["android.permission.A".to_owned()])
        );
    }

    #[test]
    fn components_are_whitelisted_by_package_and_class() {
        let dump = "Activities:\n  com.example.a/.Main filter x\n  com.other/.Foreign\n  com.example.a/.Bad-Class\n  com.example.a/9Invalid\n  ResolverTableEntry com.example.a/.NotAComponent\nServices:\n  com.example.a/.Svc\n";
        assert_eq!(
            parse_component_section(dump, "com.example.a", ComponentSection::Activities),
            Some(vec!["com.example.a/.Main".to_owned()])
        );
        assert_eq!(
            parse_component_section(dump, "com.example.a", ComponentSection::Services),
            Some(vec!["com.example.a/.Svc".to_owned()])
        );
        assert_eq!(
            parse_component_section(dump, "com.example.a", ComponentSection::Receivers),
            None
        );
    }

    #[test]
    fn present_but_empty_component_section_is_an_empty_array() {
        let dump = "Services:\nReceivers:\n  com.example.a/.R\n";
        assert_eq!(
            parse_component_section(dump, "com.example.a", ComponentSection::Services),
            Some(vec![])
        );
    }

    #[test]
    fn components_are_sorted_and_deduplicated() {
        let dump = "Providers:\n  com.example.a/z.Provider\n  com.example.a/a.Provider\n  com.example.a/z.Provider\n";
        assert_eq!(
            parse_component_section(dump, "com.example.a", ComponentSection::Providers),
            Some(vec![
                "com.example.a/a.Provider".to_owned(),
                "com.example.a/z.Provider".to_owned()
            ])
        );
    }

    #[test]
    fn class_name_grammar_matches_the_awk_regex() {
        for valid in [".Main", "com.example.Main", "a.b_c$D", ".a", "A$1"] {
            assert!(valid_class_name(valid), "{valid}");
        }
        for invalid in ["", ".", "..a", "9Invalid", "a..b", "a-b", "a/b", "é"] {
            assert!(!valid_class_name(invalid), "{invalid}");
        }
    }
}
