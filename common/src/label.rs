// --------------------------------------------------------------------
// Gufo Agent: Label definitions
// --------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// --------------------------------------------------------------------

use std::collections::BTreeMap;
use std::fmt::{self, Write};
use std::slice::Iter;

#[derive(Debug, Hash, Eq, PartialEq, Clone, Ord, PartialOrd)]
pub struct Label {
    pub key: String,
    pub value: String,
}

impl Label {
    pub fn new<K: ToString, V: ToString>(key: K, value: V) -> Label {
        Label {
            key: key.to_string(),
            value: value.to_string(),
        }
    }
    pub fn is_empty(&self) -> bool {
        self.value.is_empty()
    }
}

#[derive(Debug, Hash, Eq, PartialEq, Clone, Ord, PartialOrd, Default)]
pub struct Labels(Option<Vec<Label>>);

impl Labels {
    pub fn new(v: Vec<Label>) -> Self {
        Labels(Some(v))
    }
    pub fn len(&self) -> usize {
        match &self.0 {
            Some(x) => x.len(),
            None => 0,
        }
    }
    pub fn is_empty(&self) -> bool {
        match &self.0 {
            Some(x) => x.is_empty(),
            None => true,
        }
    }
    pub fn push(&mut self, v: Label) {
        if !v.is_empty() {
            match &mut self.0 {
                Some(x) => {
                    x.push(v);
                }
                None => {
                    self.0 = Some(vec![v]);
                }
            }
        }
    }
    //
    #[inline]
    pub fn iter(&self) -> Iter<'_, Label> {
        match &self.0 {
            Some(x) => x.iter(),
            None => Iter::default(),
        }
    }
    //
    pub fn update_map(&self, map: &mut BTreeMap<String, String>) {
        if let Some(v) = &self.0 {
            for x in v.iter() {
                if !x.is_empty() {
                    map.insert(x.key.clone(), x.value.clone());
                }
            }
        }
    }
    // Merge 2 sets of labels and return sorted  summary
    pub fn merge_sort2(v1: &Labels, v2: &Labels) -> Labels {
        if v1.is_empty() && v2.is_empty() {
            return Labels::default();
        }
        let mut map = BTreeMap::new();
        v1.update_map(&mut map);
        v2.update_map(&mut map);
        Labels::new(map.iter().map(|(k, v)| Label::new(k, v)).collect())
    }
    // Merge 3 sets of labels and return sorted summary
    pub fn merge_sort3(v1: &Labels, v2: &Labels, v3: &Labels) -> Labels {
        if v1.is_empty() && v2.is_empty() && v3.is_empty() {
            return Labels::default();
        }
        let mut map = BTreeMap::new();
        v1.update_map(&mut map);
        v2.update_map(&mut map);
        v3.update_map(&mut map);
        Labels::new(map.iter().map(|(k, v)| Label::new(k, v)).collect())
    }
    // Write labels in OpenMetrics format: key="value",key="value"
    pub fn write_openmetrics(&self, out: &mut impl fmt::Write) -> fmt::Result {
        if let Some(labels) = &self.0 {
            let mut first = true;
            for x in labels.iter() {
                if !first {
                    out.write_str(",")?;
                }
                write!(out, "{}=\"{}\"", x.key, x.value)?;
                first = false;
            }
        }
        Ok(())
    }
}

pub type LabelsConfig = Option<BTreeMap<String, String>>;

impl From<LabelsConfig> for Labels {
    fn from(value: LabelsConfig) -> Self {
        match value {
            Some(map) => Labels::new(
                map.iter()
                    .map(|(label, value)| Label::new(label.clone(), value.clone()))
                    .collect(),
            ),
            None => Labels::default(),
        }
    }
}
