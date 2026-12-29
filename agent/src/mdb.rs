// --------------------------------------------------------------------
// Gufo Agent: Metrics database
// --------------------------------------------------------------------
// Copyright (C) 2021-2026, Gufo Labs
// --------------------------------------------------------------------

use bytes::BytesMut;
use common::{AgentError, Labels, Measure, Value};
use relabel::{ActiveLabels, RelabelRuleset};
use std::collections::{BTreeMap, HashMap};
use std::fmt::{self, Write};
use std::ops::Deref;
use std::sync::Arc;
use tokio::sync::RwLock;

struct _Inner {
    data: BTreeMap<MetricFamilyKey, MetricFamilyData>,
    labels: Labels,
}

pub(crate) struct MetricsDb(Arc<RwLock<_Inner>>);

#[derive(Debug)]
pub(crate) struct MetricsData {
    pub collector: &'static str,
    // collector labels
    pub labels: Arc<Labels>,
    // Relabeling ruleset
    pub relabel: Arc<Option<RelabelRuleset>>,
    // collector measures
    pub measures: Vec<Measure>,
    // Timestamp in UNIX format
    pub ts: u64,
}

#[derive(Ord, PartialOrd, Eq, PartialEq, Debug, Clone)]
struct MetricFamilyKey {
    collector: &'static str,
    name: String,
}

#[derive(Debug)]
struct MetricFamilyData {
    help: String,
    r#type: ValueType,
    values: HashMap<Labels, MetricValue>,
}

#[derive(Debug)]
struct MetricValue {
    value: Value,
    ts: u64,
}

#[derive(Debug)]
enum ValueType {
    Counter,
    Gauge,
}

impl ValueType {
    pub fn as_str(&self) -> &'static str {
        match self {
            ValueType::Counter => "counter",
            ValueType::Gauge => "gauge",
        }
    }
}

impl From<Value> for ValueType {
    fn from(value: Value) -> Self {
        match value {
            Value::Counter(_) => ValueType::Counter,
            Value::CounterF(_) => ValueType::Counter,
            Value::Gauge(_) => ValueType::Gauge,
            Value::GaugeI(_) => ValueType::Gauge,
            Value::GaugeF(_) => ValueType::Gauge,
        }
    }
}

impl Default for MetricsDb {
    fn default() -> Self {
        Self(Arc::new(RwLock::new(_Inner {
            data: BTreeMap::new(),
            labels: Labels::default(),
        })))
    }
}

impl MetricsDb {
    pub async fn set_labels(&mut self, labels: Labels) {
        let mut db = self.0.write().await;
        db.labels = labels
    }
    pub async fn apply_data(&mut self, data: &MetricsData) {
        let mut db = self.0.write().await;
        for measure in data.measures.iter() {
            // Relabeling
            if let Some(measure) = match Option::as_ref(&data.relabel) {
                Some(ruleset) => match ruleset.process(&db.labels, &data.labels, measure) {
                    Ok(r) => r,
                    Err(e) => {
                        log::error!("Failed to relabel: {}", e);
                        continue;
                    }
                },
                None => {
                    match ActiveLabels::try_from((&db.labels, data.labels.deref(), &measure.labels))
                    {
                        Ok(labels) => Some(labels.to_measure(measure)),
                        Err(e) => {
                            log::error!("Failed to expand labels: {}", e);
                            continue;
                        }
                    }
                }
            } {
                // Check for Metric Family
                let k = MetricFamilyKey {
                    collector: data.collector,
                    name: measure.name.clone(),
                };
                // @todo: Use .get()
                // Wait for map_try_insert feature to stabilize
                if !db.data.contains_key(&k) {
                    // Insert metric family info
                    db.data.insert(
                        k.clone(),
                        MetricFamilyData {
                            help: measure.help.clone(),
                            r#type: measure.value.into(),
                            values: HashMap::new(),
                        },
                    );
                }
                if let Some(family) = db.data.get_mut(&k) {
                    // Install value if not dropped
                    family.values.insert(
                        measure.labels,
                        MetricValue {
                            value: measure.value,
                            ts: measure.timestamp.unwrap_or(data.ts),
                        },
                    );
                }
            }
        }
    }
    pub async fn write_openmetrics(&self, out: &mut BytesMut) -> Result<(), AgentError> {
        let db = self.0.read().await;
        for (family, fv) in db.data.iter() {
            if !fv.help.is_empty() {
                write!(out, "# HELP {} {}\n", family.name, fv.help)?;
            }
            write!(out, "# TYPE {} {}\n", family.name, fv.r#type.as_str())?;
            let mut items: Vec<(&Labels, &MetricValue)> = fv.values.iter().collect();
            items.sort_by(|a, b| a.0.cmp(b.0));
            for (labels, mv) in items {
                write!(out, "{}", family.name)?;
                if !labels.is_empty() {
                    write!(out, "{{")?;
                    labels.write_openmetrics(out)?;
                    write!(out, "}}")?;
                }
                write!(out, " ")?;
                write_value(out, &mv.value)?;
                if mv.ts > 0 {
                    write!(out, " {}", mv.ts)?;
                }
                write!(out, "\n")?;
            }
        }
        write!(out, "# EOF\n")?;
        Ok(())
    }
    pub async fn to_openmetrics_string(&self) -> Result<String, AgentError> {
        let mut buf = BytesMut::with_capacity(16 * 1024);
        self.write_openmetrics(&mut buf).await?;
        String::from_utf8(buf[..].to_vec()).map_err(|e| AgentError::InternalError(e.to_string()))
    }
}

impl Clone for MetricsDb {
    fn clone(&self) -> Self {
        MetricsDb(Arc::clone(&self.0))
    }
}

fn write_value(out: &mut impl fmt::Write, value: &Value) -> fmt::Result {
    match value {
        Value::Counter(v) | Value::Gauge(v) => write!(out, "{}", v),
        Value::CounterF(v) | Value::GaugeF(v) => write!(out, "{}", v),
        Value::GaugeI(v) => write!(out, "{}", v),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use common::Label;

    fn measure(name: &str, help: &str, value: Value, labels: Labels, ts: Option<u64>) -> Measure {
        Measure {
            name: name.to_string(),
            help: help.to_string(),
            value,
            labels,
            timestamp: ts,
        }
    }

    #[tokio::test]
    async fn test_write_openmetrics() {
        let mut db = MetricsDb::default();
        let data = MetricsData {
            collector: "test",
            labels: Arc::new(Labels::default()),
            relabel: Arc::new(None),
            measures: vec![
                measure(
                    "test_total",
                    "Total.",
                    Value::Counter(10),
                    Labels::default(),
                    None,
                ),
                measure(
                    "test_gauge",
                    "Gauge.",
                    Value::GaugeF(1.5),
                    Labels::new(vec![Label::new("k", "v"), Label::new("a", "b")]),
                    Some(1700000000),
                ),
            ],
            ts: 0,
        };
        db.apply_data(&data).await;
        let mut buf = BytesMut::new();
        db.write_openmetrics(&mut buf).await.unwrap();
        assert_eq!(
            String::from_utf8(buf.to_vec()).unwrap(),
            "# HELP test_gauge Gauge.\n# TYPE test_gauge gauge\ntest_gauge{a=\"b\",k=\"v\"} 1.5 1700000000\n# HELP test_total Total.\n# TYPE test_total counter\ntest_total 10\n# EOF\n",
        );
    }
}
