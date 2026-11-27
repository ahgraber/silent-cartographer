use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

pub const LIMIT: u8 = 10;

pub static GREETING: &str = "hello";

pub const TABLE: [u8; 3] = [
    1,
    2,
    3,
];

/// A walker's settings.
#[derive(Debug)]
pub struct Settings<'a> {
    items: Arc<Mutex<Vec<String>>>,
    basename: Cow<'a, [u8]>,
    pub hidden: bool,
    #[allow(dead_code)]
    pub depth: usize,
    pub lookup: HashMap<
        String,
        Vec<u8>,
    >,
}

pub struct P { pub x: u32, pub y: u32 }

pub struct Pair(pub u32, pub u32);

pub enum Matcher {
    Everything,
    Regex(String),
    Literal(String),
    Suffix { suffix: String },
    Detailed {
        #[allow(dead_code)]
        pattern: String,
        flags: u8,
    },
}

pub enum Flag { On, Off }

pub trait Describe {
    fn describe(&self) -> String;
}

impl Describe for Settings<'_> {
    #[must_use]
    fn describe(&self) -> String {
        format!("{} {}", self.hidden, self.depth)
    }
}

impl<'a> Settings<'a> {
    pub fn new(basename: &'a [u8]) -> Self {
        Settings {
            items: Arc::new(Mutex::new(Vec::new())),
            basename: Cow::Borrowed(basename),
            hidden: false,
            depth: 0,
            lookup: HashMap::new(),
        }
    }

    #[inline]
    pub fn size(&self) -> usize {
        self.items.lock().unwrap().len() + self.basename.len()
    }

    pub fn combine(
        &self,
        other: &Settings<'_>,
        extra: u8,
    ) -> usize {
        self.size() + other.size() + usize::from(extra)
    }
}

/// Counts the characters of a pattern.
#[inline]
pub fn measure(pattern: &str) -> usize {
    fn inner(text: &str) -> usize {
        text.len()
    }

    inner(pattern)
}

pub fn check(value: u8) -> bool {
    value < LIMIT
}

pub struct Holder {
    pub pair: Pair,
}

pub enum Choice {
    Settled(Flag),
    Open,
}
