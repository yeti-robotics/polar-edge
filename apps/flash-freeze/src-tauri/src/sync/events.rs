//! One independent revision graph per field. Tags are observed-remove sets:
//! a removal consumes exactly the add IDs visible to its author.
use super::{storage::hash_id, Library, Manifest, Record};
use crate::{
    error::{Error, Result},
    index::LogRow,
    logmeta::{clean_tags, Controller, Kind},
    robotmap::{RobotEntry, RobotMap},
};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};

pub type Revisions = BTreeMap<String, Vec<String>>;
#[derive(Clone, Debug, Serialize, Deserialize)]
pub(super) struct Event {
    schema: u8,
    id: String,
    pub entity: String,
    field: String,
    author: String,
    device: String,
    op: String,
    parents: Vec<String>,
    payload: String,
}
impl Event {
    pub fn valid(&self) -> bool {
        let v = &self.payload;
        self.schema == 1
            && !self.author.is_empty()
            && !self.device.is_empty()
            && !self.id.is_empty()
            && self.parents.iter().all(|p| hash_id(p))
            && match self.field.strip_prefix("tag:") {
                Some(tag) => {
                    hash_id(&self.entity)
                        && !tag.is_empty()
                        && match self.op.as_str() {
                            "add" => {
                                self.parents.is_empty() && tag == v.to_lowercase() && clean_tags(std::slice::from_ref(v)) == [v.clone()]
                            }
                            "remove" => !self.parents.is_empty() && v.is_empty(),
                            _ => false,
                        }
                }
                None => {
                    matches!(self.op.as_str(), "set" | "resolve")
                        && if self.entity == "robots" {
                            crate::logmeta::clean_serial(&self.field).as_deref() == Some(&self.field) && v.chars().count() <= 40
                        } else {
                            hash_id(&self.entity)
                                && match self.field.as_str() {
                                    "kind" => Kind::parse(v).is_some(),
                                    "controller" => Controller::parse(v).is_some(),
                                    "notes" | "event" | "match" => true,
                                    _ => false,
                                }
                        }
                }
            }
    }
}
#[derive(Default)]
pub(super) struct State {
    pub manifest: Option<Box<Manifest>>,
    heads: BTreeMap<String, BTreeMap<String, Event>>,
}
impl State {
    fn revisions(&self) -> Revisions {
        self.heads.iter().map(|(k, h)| (k.clone(), h.keys().cloned().collect())).collect()
    }
    pub(super) fn conflicts(&self, entity: &str) -> Vec<Conflict> {
        self.heads
            .iter()
            .filter(|(f, h)| !f.starts_with("tag:") && h.values().map(|e| &e.payload).collect::<BTreeSet<_>>().len() > 1)
            .map(|(field, h)| Conflict {
                name: self.manifest.as_ref().map(|m| m.name.clone()).unwrap_or_else(|| entity.to_owned()),
                entity: entity.into(),
                field: field.clone(),
                versions: h
                    .iter()
                    .map(|(k, e)| Version { revision: k.clone(), author: e.author.clone(), value: e.payload.clone() })
                    .collect(),
            })
            .collect()
    }
}
#[derive(Serialize, Deserialize)]
pub struct Version {
    revision: String,
    author: String,
    value: String,
}
#[derive(Serialize, Deserialize)]
pub struct Conflict {
    pub name: String,
    pub entity: String,
    pub field: String,
    pub versions: Vec<Version>,
}
#[derive(Serialize, Deserialize, Clone, Default)]
pub struct RobotSnapshot {
    pub robots: Vec<RobotEntry>,
    pub revisions: Revisions,
}
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct MetaEdit {
    pub base: LogRow,
    pub kind: String,
    pub event: Option<String>,
    pub match_label: Option<String>,
    pub tags: Vec<String>,
    pub notes: String,
    pub controller: String,
}
#[derive(Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct TagSummary {
    updated: usize,
    unchanged: usize,
    failed: usize,
    first_error: Option<String>,
}
impl Library {
    pub(super) fn state(&self, entity: &str) -> Result<State> {
        let mut out = State::default();
        let mut pending = vec![];
        for (key, r) in self.records(entity)? {
            match r {
                Record::Log(m) => {
                    // Stable representative of aliases, independent of discovery order.
                    if out.manifest.as_ref().is_none_or(|old| (&m.name, &m.path) < (&old.name, &old.path)) {
                        out.manifest = Some(m)
                    }
                }
                Record::Edit(e) => pending.push((key, e)),
            }
        }
        let mut ready = BTreeMap::new();
        while !pending.is_empty() {
            let before = pending.len();
            pending.retain(|(key, e)| {
                if !e.parents.iter().all(|p| ready.get(p) == Some(&e.field)) {
                    return true;
                }
                ready.insert(key.clone(), e.field.clone());
                let h = out.heads.entry(e.field.clone()).or_default();
                for p in &e.parents {
                    h.remove(p);
                }
                if e.op != "remove" {
                    h.insert(key.clone(), e.clone());
                }
                false
            });
            if pending.len() == before {
                break;
            }
        }
        let revisions = out.revisions();
        if let Some(m) = &mut out.manifest {
            m.revisions = revisions;
            for (field, heads) in &out.heads {
                let Some(e) = heads.values().next() else { continue };
                let v = &e.payload;
                let opt = || (!v.is_empty()).then(|| v.clone());
                match field.as_str() {
                    "notes" => m.meta.notes = v.clone(),
                    "event" => m.meta.event = opt(),
                    "match" => m.meta.match_label = opt(),
                    "kind" => m.meta.kind = Kind::parse(v).unwrap_or_default(),
                    "controller" => m.meta.controller = Controller::parse(v).unwrap_or_default(),
                    _ => m.meta.tags.push(v.clone()),
                }
            }
        }
        Ok(out)
    }
    fn change(&self, entity: &str, field: &str, value: &str, base: &Revisions, op: &str) -> Record {
        Record::Edit(Event {
            schema: 1,
            id: ulid::Ulid::new().to_string(),
            entity: entity.into(),
            field: field.into(),
            author: self.author.clone(),
            device: self.device.clone(),
            op: op.into(),
            parents: if op == "add" { vec![] } else { base.get(field).cloned().unwrap_or_default() },
            payload: value.into(),
        })
    }
    pub fn conflicts(&self) -> Result<Vec<Conflict>> {
        let c = self.index.journal();
        let mut st = c.prepare("SELECT body FROM conflicts ORDER BY entity")?;
        let mut out = vec![];
        for row in st.query_map([], |r| r.get::<_, String>(0))? {
            out.extend(serde_json::from_str::<Vec<Conflict>>(&row?)?)
        }
        Ok(out)
    }
    pub fn resolve(&self, id: &str, field: &str, parents: Vec<String>, choice: &str) -> Result<()> {
        let s = self.state(id)?;
        let rev = s.revisions();
        if rev.get(field) != Some(&parents) {
            return Err(Error::Conflict("Revisions changed. Review the new choices.".into()));
        }
        let e = s.heads[field].get(choice).ok_or_else(|| Error::Config("Unknown revision".into()))?;
        self.commit(vec![self.change(id, field, &e.payload, &rev, "resolve")])?;
        Ok(())
    }
    pub fn edit_meta(&self, id: &str, edit: MetaEdit) -> Result<LogRow> {
        let old = edit.base;
        if old.id != id || self.index.log(id)?.is_none() {
            return Err(Error::NotFound(id.into()));
        }
        let mut ops = vec![];
        let event = edit.event.unwrap_or_default().trim().to_string();
        let label = edit.match_label.unwrap_or_default().trim().to_uppercase();
        for (field, a, b) in [
            ("event", old.event.as_deref().unwrap_or(""), event.as_str()),
            ("match", old.match_label.as_deref().unwrap_or(""), label.as_str()),
            ("kind", &old.kind, &edit.kind),
            ("controller", &old.controller, &edit.controller),
            ("notes", &old.notes, &edit.notes),
        ] {
            if a != b {
                if old.revisions.get(field).is_some_and(|p| p.len() > 1) && self.state(id)?.conflicts(id).iter().any(|c| c.field == field) {
                    return Err(Error::Conflict("Resolve competing edits before changing this field".into()));
                }
                ops.push(self.change(id, field, b, &old.revisions, "set"))
            }
        }
        let tags = clean_tags(&edit.tags);
        for tag in &old.tags {
            if !tags.iter().any(|v| v.to_lowercase() == tag.to_lowercase()) {
                ops.push(self.change(id, &format!("tag:{}", tag.to_lowercase()), "", &old.revisions, "remove"))
            }
        }
        for tag in tags {
            if !old.tags.iter().any(|v| v.to_lowercase() == tag.to_lowercase()) {
                ops.push(self.change(id, &format!("tag:{}", tag.to_lowercase()), &tag, &old.revisions, "add"))
            }
        }
        self.commit(ops)?;
        self.index.log(id)?.ok_or_else(|| Error::NotFound(id.into()))
    }
    pub fn add_tags(&self, ids: &[String], tags: &[String]) -> Result<TagSummary> {
        let tags = clean_tags(tags);
        if tags.is_empty() {
            return Err(Error::Config("Type a tag".into()));
        }
        let mut result = TagSummary::default();
        for chunk in ids.chunks(250) {
            let mut ops = vec![];
            for id in chunk {
                let Some(row) = self.index.log(id)? else {
                    result.failed += 1;
                    continue;
                };
                let n = ops.len();
                for t in &tags {
                    if !row.tags.iter().any(|v| v.to_lowercase() == t.to_lowercase()) {
                        ops.push(self.change(id, &format!("tag:{}", t.to_lowercase()), t, &row.revisions, "add"))
                    }
                }
                if n == ops.len() {
                    result.unchanged += 1
                } else {
                    result.updated += 1
                }
            }
            self.commit(ops)?;
        }
        Ok(result)
    }
    pub fn robot_map(&self) -> Result<RobotSnapshot> {
        let s = self.state("robots")?;
        Ok(RobotSnapshot {
            robots: s
                .heads
                .iter()
                .filter_map(|(serial, h)| {
                    let name = h.values().next()?.payload.clone();
                    (!name.is_empty()).then(|| RobotEntry { serial: serial.clone(), name })
                })
                .collect(),
            revisions: s.revisions(),
        })
    }
    pub fn save_robot_map(&self, base: &RobotSnapshot, new: &RobotMap) -> Result<RobotSnapshot> {
        let old = RobotMap { robots: base.robots.clone() };
        let keys: BTreeSet<_> = old.robots.iter().chain(&new.robots).map(|r| &r.serial).collect();
        let mut ops = vec![];
        for serial in keys {
            if old.name_for(serial) != new.name_for(serial) {
                if self.state("robots")?.conflicts("robots").iter().any(|c| &c.field == serial) {
                    return Err(Error::Conflict("Resolve the competing robot names first".into()));
                }
                ops.push(self.change("robots", serial, new.name_for(serial).unwrap_or(""), &base.revisions, "set"));
            }
        }
        self.commit(ops)?;
        self.robot_map()
    }
}

impl Library {
    fn seed(&self, id: &str, field: &str, value: &str, op: &str) -> Record {
        let mut r = self.change(id, field, value, &Revisions::new(), op);
        if let Record::Edit(e) = &mut r {
            e.author = "Legacy import".into();
            e.device = "migration".into();
            e.id = super::storage::digest(&serde_json::to_vec(&(id, field, value)).unwrap());
        }
        r
    }
    pub fn import_robots(&self, map: &RobotMap) -> Result<()> {
        self.commit(map.robots.iter().map(|r| self.seed("robots", &r.serial, &r.name, "set")).collect())?;
        self.flush()
    }
    // Stable seed IDs make an interrupted import repeatable. Legacy values are
    // root revisions so later edits never overwrite a concurrent import.
    pub fn import_record(&self, mut m: Manifest) -> Result<()> {
        let mut ops = vec![];
        let notes = std::mem::take(&mut m.meta.notes);
        let tags = std::mem::take(&mut m.meta.tags);
        let mut seed = |field: &str, value: &str, op: &str| ops.push(self.seed(&m.id, field, value, op));
        for (field, value) in [
            ("kind", m.meta.kind.as_str()),
            ("controller", m.meta.controller.as_str()),
            ("event", m.meta.event.as_deref().unwrap_or("")),
            ("match", m.meta.match_label.as_deref().unwrap_or("")),
        ] {
            seed(field, value, "set")
        }
        if !notes.is_empty() {
            seed("notes", &notes, "set")
        }
        for t in tags {
            seed(&format!("tag:{}", t.to_lowercase()), &t, "add")
        }
        ops.push(Record::Log(Box::new(m)));
        self.commit(ops)?;
        self.flush()
    }
}
