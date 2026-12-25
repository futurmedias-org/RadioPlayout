//! ViewModels de la session de demonstration du client C#, tels que `reference-ui --session` les a ecrits.

use std::{
    cell::{Cell, RefCell},
    collections::{BTreeSet, HashMap},
    path::Path,
    rc::Rc,
};

use radio_ui::{
    model::{Bindable, Data, Trigger},
    value::Value,
};
use serde_json::Value as Json;

/// Un objet du fichier. Ses membres se lisent, s'ecrivent, et previennent de leurs changements comme ceux d'un vrai ViewModel.
pub struct Node {
    type_name: &'static str,
    bases: Vec<String>,
    text: Option<String>,
    members: RefCell<HashMap<String, Value>>,
    changed: Trigger,
    /// Pour une action : possible sans parametre, et avec ceux que les vues donnent.
    can: Option<bool>,
    can_with: RefCell<Vec<(Value, bool)>>,
    executed: Cell<u32>,
    /// Membres lus : le fichier peut se reduire a eux.
    read: RefCell<BTreeSet<String>>,
}

impl Node {
    pub fn get(&self, name: &str) -> Value {
        self.members.borrow().get(name).cloned().unwrap_or(Value::Null)
    }

    pub fn set(&self, name: &str, value: Value) {
        self.members.borrow_mut().insert(name.to_owned(), value);
        self.changed.raise();
    }

    pub fn executed(&self) -> u32 {
        self.executed.get()
    }
}

impl Bindable for Node {
    fn type_name(&self) -> &'static str {
        self.type_name
    }

    fn is_type(&self, name: &str) -> bool {
        self.type_name == name || self.bases.iter().any(|base| base == name)
    }

    fn member(&self, name: &str) -> Option<Value> {
        self.changed.track();
        self.read.borrow_mut().insert(name.to_owned());
        self.members.borrow().get(name).cloned()
    }

    fn assign(&self, name: &str, value: &Value) -> bool {
        self.set(name, value.clone());
        true
    }

    fn can_execute(&self, parameter: &Value) -> Option<bool> {
        let given = self
            .can_with
            .borrow()
            .iter()
            .find(|(known, _)| known == parameter)
            .map(|(_, can)| *can);
        given.or(self.can)
    }

    fn execute(&self, parameter: &Value) -> bool {
        let can = self.can_execute(parameter) == Some(true);
        self.executed.set(self.executed.get() + u32::from(can));
        can
    }

    fn display(&self) -> String {
        self.text.clone().unwrap_or_else(|| self.type_name.to_owned())
    }
}

/// Graphe charge, et de quoi le reduire a ce que les vues lisent.
pub struct Session {
    pub nodes: Vec<Rc<Node>>,
    json: Vec<Json>,
}

impl Session {
    pub fn load(path: &Path) -> Self {
        let text = std::fs::read_to_string(path).unwrap_or_else(|error| panic!("{} : {error}", path.display()));
        let json: Vec<Json> = serde_json::from_str(&text).unwrap();
        let texts = |object: &Json, name: &str| -> Vec<String> {
            let list = object[name].as_array().into_iter().flatten();
            list.map(|name| name.as_str().unwrap().to_owned()).collect()
        };
        let nodes: Vec<Rc<Node>> = json
            .iter()
            .map(|object| {
                Rc::new(Node {
                    // Quelques dizaines de noms, pour la duree d'un test.
                    type_name: String::leak(object["type"].as_str().unwrap().to_owned()),
                    bases: texts(object, "bases"),
                    text: object["text"].as_str().map(str::to_owned),
                    members: RefCell::default(),
                    changed: Trigger::default(),
                    can: object["can"].as_bool(),
                    can_with: RefCell::default(),
                    executed: Cell::new(0),
                    read: RefCell::default(),
                })
            })
            .collect();
        for (object, node) in json.iter().zip(&nodes) {
            let members = object["members"].as_object().into_iter().flatten();
            let members = members.map(|(name, value)| (name.clone(), read_value(value, &nodes))).collect();
            node.members.replace(members);
            let with = object["with"].as_array().into_iter().flatten();
            node.can_with.replace(
                with.map(|use_| (read_value(&use_[0], &nodes), use_[1].as_bool().unwrap()))
                    .collect(),
            );
        }
        Self { nodes, json }
    }

    pub fn root(&self) -> Value {
        Value::Data(Data::new(self.nodes[0].clone()))
    }

    pub fn find(&self, type_name: &str) -> &Rc<Node> {
        let found = self.nodes.iter().find(|node| node.type_name == type_name);
        found.unwrap_or_else(|| panic!("aucun {type_name}"))
    }

    /// Reecrit le fichier avec les seuls membres lus depuis le chargement, et les objets qu'ils citent.
    pub fn save_what_was_read(&self, path: &Path) {
        let mut ranks: Vec<usize> = vec![0];
        let mut kept = Vec::new();
        let mut next = 0;
        while let Some(rank) = ranks.get(next).copied() {
            next += 1;
            let mut object = self.json[rank].clone();
            let read = self.nodes[rank].read.borrow();
            if let Some(members) = object["members"].as_object_mut() {
                members.retain(|name, _| read.contains(name));
                members.values_mut().for_each(|value| renumber(value, &mut ranks));
            }
            if let Some(with) = object.get_mut("with") {
                renumber(with, &mut ranks);
            }
            kept.push(object.to_string());
        }
        std::fs::write(path, format!("[{}]\n", kept.join(",\n"))).unwrap();
    }
}

fn renumber(value: &mut Json, ranks: &mut Vec<usize>) {
    match value {
        Json::Array(items) => items.iter_mut().for_each(|item| renumber(item, ranks)),
        Json::Object(object) => {
            if let Some(rank) = object.get_mut("ref") {
                let old = rank.as_u64().unwrap() as usize;
                let new = ranks.iter().position(|known| *known == old).unwrap_or_else(|| {
                    ranks.push(old);
                    ranks.len() - 1
                });
                *rank = new.into();
            }
        }
        _ => {}
    }
}

fn read_value(json: &Json, nodes: &[Rc<Node>]) -> Value {
    match json {
        Json::Null => Value::Null,
        Json::Bool(value) => Value::Bool(*value),
        Json::Number(number) => number.as_i64().map_or_else(|| Value::Double(number.as_f64().unwrap()), Value::Int),
        Json::String(text) => Value::text(text),
        Json::Array(items) => Value::List(items.iter().map(|item| read_value(item, nodes)).collect()),
        Json::Object(object) => {
            let (tag, value) = object.iter().next().unwrap();
            let text = || value.as_str().unwrap();
            match tag.as_str() {
                "ref" => Value::Data(Data::new(nodes[value.as_u64().unwrap() as usize].clone())),
                "number" => Value::Double(text().replace("Infinity", "inf").parse().unwrap()),
                "time" => Value::Time(text().parse().unwrap()),
                "bytes" => {
                    let digits = text().as_bytes().as_chunks::<2>().0;
                    let byte = |pair: &[u8; 2]| u8::from_str_radix(std::str::from_utf8(pair).unwrap(), 16).unwrap();
                    Value::Bytes(digits.iter().map(byte).collect())
                }
                _ => Value::text(text()),
            }
        }
    }
}
