// SPDX-License-Identifier: Apache-2.0
//! The variables of a run, and which block sees which of them.
//!
//! A block sees the variables of the blocks around it. A value goes to the
//! variable that is there already, and otherwise to the whole run, also from
//! within a block. Two things belong to a block alone: `repeat`, and what has
//! come of a wait (`wait`) in one of several branches side by side.
//!
//! # Upstream: `homeassistant/helpers/script_variables.py::ScriptRunVariables`

use std::sync::Arc;

use minijinja::value::Value;
use parking_lot::Mutex;

use crate::template::Variables;

#[derive(Clone)]
pub struct Scope(Arc<Block>);

struct Block {
    /// The block around it; the run itself has none.
    around: Option<Scope>,
    own: Mutex<Variables>,
    /// What stays inside, if this is a branch.
    kept: Option<Mutex<Variables>>,
}

impl Scope {
    pub fn of_run(variables: Variables) -> Self {
        Self(Arc::new(Block {
            around: None,
            own: Mutex::new(variables),
            kept: None,
        }))
    }

    /// A block inside this one, `is_branch` if others run beside it.
    pub fn inside(&self, is_branch: bool) -> Self {
        Self(Arc::new(Block {
            around: Some(self.clone()),
            own: Mutex::default(),
            kept: is_branch.then(Mutex::default),
        }))
    }

    /// Everything that can be seen from here.
    pub fn all(&self) -> Variables {
        let mut all = self.0.around.as_ref().map(Self::all).unwrap_or_default();
        if let Some(kept) = &self.0.kept {
            all.extend(kept.lock().clone());
        }
        all.extend(self.0.own.lock().clone());
        all
    }

    pub fn set(&self, name: &str, value: Value) {
        self.assign(name, value, false);
    }

    /// What has come of a wait, which other branches do not hear of.
    pub fn set_wait(&self, value: Value) {
        self.assign("wait", value, true);
    }

    fn assign(&self, name: &str, value: Value, is_kept: bool) {
        let mut own = self.0.own.lock();
        let Some(around) = self.0.around.as_ref().filter(|_| !own.contains_key(name)) else {
            own.insert(name.to_owned(), value);
            return;
        };
        drop(own);
        if let Some(kept) = &self.0.kept {
            if is_kept {
                kept.lock().insert(name.to_owned(), value);
                return;
            }
            kept.lock().remove(name);
        }
        around.assign(name, value, is_kept);
    }

    /// A variable of this block.
    pub fn define(&self, name: &str, value: Value) {
        self.0.own.lock().insert(name.to_owned(), value);
    }
}
