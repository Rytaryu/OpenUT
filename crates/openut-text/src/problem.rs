use std::fmt;

/// One mistake in the wording files, with the place to correct.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problem {
    pub file: String,
    pub item: Option<String>,
    /// The language or the field of the item.
    pub field: Option<String>,
    pub message: String,
}

impl Problem {
    pub(crate) fn file(file: &str, message: impl Into<String>) -> Self {
        Self {
            file: file.to_owned(),
            item: None,
            field: None,
            message: message.into(),
        }
    }

    pub(crate) fn item(file: &str, item: &str, message: impl Into<String>) -> Self {
        Self {
            item: Some(item.to_owned()),
            ..Self::file(file, message)
        }
    }

    pub(crate) fn field(file: &str, item: &str, field: &str, message: impl Into<String>) -> Self {
        Self {
            field: Some(field.to_owned()),
            ..Self::item(file, item, message)
        }
    }
}

impl fmt::Display for Problem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.file)?;
        if let Some(item) = &self.item {
            write!(f, " [{item}]")?;
        }
        if let Some(field) = &self.field {
            write!(f, " {field}")?;
        }
        write!(f, ": {}", self.message)
    }
}

/// Every mistake found in one reading, so that they can be corrected together.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Problems(pub Vec<Problem>);

impl fmt::Display for Problems {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        for (index, problem) in self.0.iter().enumerate() {
            if index > 0 {
                f.write_str("\n")?;
            }
            write!(f, "{problem}")?;
        }
        Ok(())
    }
}

impl std::error::Error for Problems {}
