const LEARNING_RULES: [&str; 6] = [
    "floor_self",
    "loss_solve",
    "outlier_keep",
    "prior_early",
    "resume_guard",
    "torso_far",
];

pub fn legacy_learning_args() -> impl Iterator<Item = String> {
    LEARNING_RULES
        .into_iter()
        .flat_map(|name| ["--set".into(), format!("{name}=0")])
}

fn map(fields: &[String], indent: Option<usize>) -> String {
    match (fields.is_empty(), indent) {
        (true, _) => "{}".into(),
        (false, None) => format!("{{{}}}", fields.join(", ")),
        (false, Some(indent)) => {
            let closing = " ".repeat(indent);
            let entry = format!("\n{closing}  ");
            format!(
                "{{{entry}{}\n{closing}}}",
                fields.join(&format!(",{entry}"))
            )
        }
    }
}

/// Restore each exact settings echo after the other historical switches have
/// been removed. The old base has an empty map; the guard keeps `runaway`.
pub fn without_learning_rule_echoes(mut output: String, compared: bool, json: bool) -> String {
    let base = LEARNING_RULES.map(|name| format!(r#""{name}": "0""#));
    let runaway = r#""runaway": "true""#.to_owned();
    let mut guard = base.to_vec();
    guard.insert(base.len() - 1, runaway.clone());
    let echoes: &[(&str, Option<usize>)] = match (compared, json) {
        (false, false) => &[("変更した設定: ", None)],
        (false, true) => &[("\"overrides\": ", Some(2))],
        (true, false) => &[(" set=", None), ("変更した設定: ", None)],
        (true, true) => &[("\"overrides\": ", Some(6)), ("\"overrides\": ", Some(12))],
    };
    for &(prefix, indent) in echoes {
        let original = format!("{prefix}{}", map(&base, indent));
        assert_eq!(output.matches(&original).count(), 1, "{original}");
        output = output.replace(&original, &format!("{prefix}{{}}"));
        if compared {
            let original = format!("{prefix}{}", map(&guard, indent));
            let expected = format!("{prefix}{}", map(std::slice::from_ref(&runaway), indent));
            assert_eq!(output.matches(&original).count(), 1, "{original}");
            output = output.replace(&original, &expected);
        }
    }
    for field in &base {
        assert!(!output.contains(field), "{field}");
    }
    output
}
