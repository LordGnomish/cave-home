// SPDX-License-Identifier: Apache-2.0
//! A folder with the files of a home, for one test.

use cave_home_configuration::{Configuration, Node, Problem, Section, Value};
use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};

pub type TestError = Box<dyn std::error::Error>;
pub type TestResult = Result<(), TestError>;

/// Tells the folders of one test process apart.
static NUMBER: AtomicU32 = AtomicU32::new(0);

/// The folder of a home, removed when the test is over.
pub struct Folder(PathBuf);

impl Folder {
    /// A folder with these files: their names and what is in them.
    pub fn with(files: &[(&str, &str)]) -> std::io::Result<Self> {
        let number = NUMBER.fetch_add(1, Ordering::Relaxed);
        let name = format!("cave-home-configuration-{}-{number}", std::process::id());
        let folder = Self(std::env::temp_dir().join(name));
        let _ = fs::remove_dir_all(&folder.0);
        fs::create_dir_all(&folder.0)?;
        for (name, content) in files {
            folder.write(name, content)?;
        }
        Ok(folder)
    }

    pub fn write(&self, name: &str, content: &str) -> std::io::Result<()> {
        let path = self.0.join(name);
        fs::create_dir_all(path.parent().unwrap_or(&self.0))?;
        fs::write(path, content)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    /// The `configuration.yaml` in it, which has to be readable.
    pub fn read(&self) -> Result<Configuration, TestError> {
        match Configuration::read(&self.0) {
            Ok(Some(configuration)) => Ok(configuration),
            Ok(None) => Err("there is no configuration.yaml".into()),
            Err(problems) => Err(told(&problems).into()),
        }
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// The problems as a person reads them, a line for each.
pub fn told(problems: &[Problem]) -> String {
    let lines: Vec<String> = problems.iter().map(ToString::to_string).collect();
    lines.join("\n")
}

/// What is in the section `name`.
pub fn section<'c>(home: &'c Configuration, name: &str) -> Result<&'c Section, TestError> {
    let mut sections = home.sections.iter();
    let found = sections.find(|section| section.name == name);
    found.ok_or_else(|| format!("there is no section `{name}`").into())
}

/// The content of the section `name`, which has to be all right.
pub fn content<'c>(home: &'c Configuration, name: &str) -> Result<&'c Node, TestError> {
    let section = section(home, name)?;
    section.content.as_ref().map_err(|told_| told(told_).into())
}

/// What is wrong with the section `name`.
pub fn mistakes(home: &Configuration, name: &str) -> Result<String, TestError> {
    match &section(home, name)?.content {
        Ok(node) => Err(format!("nothing is wrong with it: {}", shown(node)).into()),
        Err(problems) => Ok(told(problems)),
    }
}

/// `node` in one line: texts without quotes as they are, the others in quotes,
/// nothing as `~`.
pub fn shown(node: &Node) -> String {
    let mut line = String::new();
    show(node, &mut line);
    line
}

fn show(node: &Node, line: &mut String) {
    // Writing to a text does not fail.
    let _ = match &node.value {
        Value::Nothing => write!(line, "~"),
        Value::Text { text, plain: true } => write!(line, "{text}"),
        Value::Text { text, plain: false } => write!(line, "{text:?}"),
        Value::List(items) => {
            line.push('[');
            for (index, item) in items.iter().enumerate() {
                line.push_str(if index == 0 { "" } else { ", " });
                show(item, line);
            }
            write!(line, "]")
        }
        Value::Fields(fields) => {
            line.push('{');
            for (index, field) in fields.iter().enumerate() {
                line.push_str(if index == 0 { "" } else { ", " });
                line.push_str(&field.name);
                line.push_str(": ");
                show(&field.value, line);
            }
            write!(line, "}}")
        }
    };
}
