use crate::ModelName;

#[derive(Clone, Debug, PartialEq)]
pub(in crate::adapter) struct OpenAIModel {
    model_name: ModelName,
    family: Option<(usize, usize)>,
    version: Option<f64>,
    version_range: Option<(usize, usize)>,
}

impl OpenAIModel {
    pub fn parse(model_name: ModelName) -> Self {
        let (ns_opt, name) = model_name.namespace_and_name();
        let base_offset = if let Some(ns) = ns_opt {
            ns.len() + 2
        } else {
            0
        };

        if name.is_empty() {
            return Self {
                model_name,
                family: None,
                version: None,
                version_range: None,
            };
        }

        let mut trimmed_name = name;
        for qualifier in [
            "-low", "-medium", "-high", "-max", "-none", "-zero", "-xhigh",
        ] {
            if trimmed_name.ends_with(qualifier) {
                trimmed_name = &trimmed_name[..trimmed_name.len() - qualifier.len()];
                break;
            }
        }

        let (trimmed_name, _) = extract_snapshot(trimmed_name, base_offset);

        let (family, version, version_range, _) =
            resolve_components(trimmed_name, base_offset);

        Self {
            model_name,
            family,
            version,
            version_range,
        }
    }
}

impl OpenAIModel {
    pub fn family(&self) -> Option<&str> {
        self.family
            .map(|(start, end)| &self.model_name.as_str()[start..end])
    }

    pub fn version(&self) -> Option<f64> {
        self.version
    }

    pub fn version_str(&self) -> Option<&str> {
        self.version_range
            .map(|(start, end)| &self.model_name.as_str()[start..end])
    }

    pub fn requires_explicit_cache(&self) -> bool {
        if self.family() != Some("gpt") {
            return false;
        }

        if let Some(version_str) = self.version_str() {
            let mut parts = version_str.split('.');
            let major = parts.next().and_then(|p| p.parse::<u32>().ok());
            let minor = parts.next().and_then(|p| p.parse::<u32>().ok());

            match (major, minor) {
                (Some(major), Some(minor)) => major > 5 || (major == 5 && minor >= 6),
                (Some(major), None) => major > 5,
                _ => false,
            }
        } else {
            false
        }
    }
}

impl From<&str> for OpenAIModel {
    fn from(s: &str) -> Self {
        Self::parse(ModelName::from(s))
    }
}

fn extract_snapshot(name: &str, base_offset: usize) -> (&str, Option<(usize, usize)>) {
    let bytes = name.as_bytes();

    if name.len() >= 11 && bytes[name.len() - 11] == b'-' {
        let candidate = &name[name.len() - 10..];
        let cand_bytes = candidate.as_bytes();
        if cand_bytes[0..4].iter().all(|b| b.is_ascii_digit())
            && cand_bytes[4] == b'-'
            && cand_bytes[5..7].iter().all(|b| b.is_ascii_digit())
            && cand_bytes[7] == b'-'
            && cand_bytes[8..10].iter().all(|b| b.is_ascii_digit())
            && let (Ok(month), Ok(day)) = (
                candidate[5..7].parse::<u32>(),
                candidate[8..10].parse::<u32>(),
            )
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
        {
            let start = base_offset + (name.len() - 10);
            let end = base_offset + name.len();
            let remaining = &name[..name.len() - 11];
            return (remaining, Some((start, end)));
        }
    }

    if name.len() >= 9 && bytes[name.len() - 9] == b'-' {
        let candidate = &name[name.len() - 8..];
        if candidate.bytes().all(|b| b.is_ascii_digit())
            && let (Ok(year), Ok(month), Ok(day)) = (
                candidate[0..4].parse::<u32>(),
                candidate[4..6].parse::<u32>(),
                candidate[6..8].parse::<u32>(),
            )
            && (1990..=2099).contains(&year)
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
        {
            let start = base_offset + (name.len() - 8);
            let end = base_offset + name.len();
            let remaining = &name[..name.len() - 9];
            return (remaining, Some((start, end)));
        }
    }

    if name.len() >= 5 && bytes[name.len() - 5] == b'-' {
        let candidate = &name[name.len() - 4..];
        if candidate.bytes().all(|b| b.is_ascii_digit())
            && let (Ok(month), Ok(day)) = (
                candidate[0..2].parse::<u32>(),
                candidate[2..4].parse::<u32>(),
            )
            && (1..=12).contains(&month)
            && (1..=31).contains(&day)
        {
            let start = base_offset + (name.len() - 4);
            let end = base_offset + name.len();
            let remaining = &name[..name.len() - 5];
            return (remaining, Some((start, end)));
        }
    }

    (name, None)
}

type ResolvedComponents = (
    Option<(usize, usize)>,
    Option<f64>,
    Option<(usize, usize)>,
    Option<(usize, usize)>,
);

fn resolve_components(name: &str, base_offset: usize) -> ResolvedComponents {
    if let Some(rest) = name.strip_prefix("gpt-oss") {
        let fam_range = (base_offset, base_offset + 7);
        let remainder = if let Some(stripped) = rest.strip_prefix('-') {
            stripped
        } else {
            rest
        };
        let variant_range = if !remainder.is_empty() {
            let rem_start = name.len() - remainder.len();
            Some((base_offset + rem_start, base_offset + name.len()))
        } else {
            None
        };
        return (Some(fam_range), None, None, variant_range);
    }

    if name.starts_with('o') && name.len() > 1 && name.as_bytes()[1].is_ascii_digit() {
        let mut digit_end = 1;
        while digit_end < name.len() && name.as_bytes()[digit_end].is_ascii_digit() {
            digit_end += 1;
        }
        if digit_end == name.len() || name.as_bytes()[digit_end] == b'-' {
            let fam_range = (base_offset, base_offset + digit_end);
            let variant_range = if digit_end < name.len() && name.as_bytes()[digit_end] == b'-' {
                let rem_start = digit_end + 1;
                if rem_start < name.len() {
                    Some((base_offset + rem_start, base_offset + name.len()))
                } else {
                    None
                }
            } else {
                None
            };
            return (Some(fam_range), None, None, variant_range);
        }
    }

    if let Some(rest) = name.strip_prefix("chatgpt") {
        let fam_range = (base_offset, base_offset + 7);
        let (rem_str, rem_offset) = if let Some(stripped) = rest.strip_prefix('-') {
            (stripped, 8)
        } else {
            (rest, 7)
        };
        let (version, version_range, variant) =
            parse_version_and_variant(rem_str, base_offset + rem_offset);
        return (Some(fam_range), version, version_range, variant);
    }

    if let Some(rest) = name.strip_prefix("gpt-") {
        let fam_range = (base_offset, base_offset + 3);
        let (version, version_range, variant) = parse_version_and_variant(rest, base_offset + 4);
        return (Some(fam_range), version, version_range, variant);
    } else if name == "gpt" {
        let fam_range = (base_offset, base_offset + 3);
        return (Some(fam_range), None, None, None);
    } else if name.starts_with("gpt") && name.len() > 3 && name.as_bytes()[3].is_ascii_digit() {
        let fam_range = (base_offset, base_offset + 3);
        let (version, version_range, variant) =
            parse_version_and_variant(&name[3..], base_offset + 3);
        return (Some(fam_range), version, version_range, variant);
    }

    const LEGACY_PREFIXES: &[(&str, usize)] = &[("text-embedding", 14), ("codex", 5)];

    for &(prefix, len) in LEGACY_PREFIXES {
        if name.starts_with(prefix) {
            let fam_range = (base_offset, base_offset + len);

            return (Some(fam_range), None, None, None);
        }
    }

    (None, None, None, None)
}

type VersionAndVariant = (Option<f64>, Option<(usize, usize)>, Option<(usize, usize)>);

fn parse_version_and_variant(remainder: &str, remainder_offset: usize) -> VersionAndVariant {
    if remainder.is_empty() {
        return (None, None, None);
    }

    let first_hyphen_idx = remainder.find('-');
    let (first_token, token_remainder) = match first_hyphen_idx {
        Some(idx) => (&remainder[..idx], Some(&remainder[idx + 1..])),
        None => (remainder, None),
    };

    if is_numeric_token(first_token) {
        let version = first_token.parse::<f64>().ok();
        let ver_range = Some((remainder_offset, remainder_offset + first_token.len()));
        let variant = if let Some(rest) = token_remainder
            && !rest.is_empty()
            && let Some(idx) = first_hyphen_idx
        {
            let var_start = remainder_offset + idx + 1;
            let var_end = remainder_offset + remainder.len();
            Some((var_start, var_end))
        } else {
            None
        };
        (version, ver_range, variant)
    } else {
        let var_start = remainder_offset;
        let var_end = remainder_offset + remainder.len();
        (None, None, Some((var_start, var_end)))
    }
}

fn is_numeric_token(s: &str) -> bool {
    if s.is_empty() {
        return false;
    }
    let mut has_digit = false;
    let mut dot_count = 0;
    for b in s.bytes() {
        if b.is_ascii_digit() {
            has_digit = true;
        } else if b == b'.' {
            dot_count += 1;
        } else {
            return false;
        }
    }
    has_digit && dot_count <= 1
}
