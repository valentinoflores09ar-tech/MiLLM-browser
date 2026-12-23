//! Consola Interna de MiLLM: buffer circular de logs que se muestra en vivo
//! en la interfaz del navegador.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

const DEFAULT_CAPACITY: usize = 500;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum LogLevel {
    Info,
    Warn,
    Error,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogEntry {
    pub ts_unix: u64,
    pub level: LogLevel,
    pub message: String,
}

#[derive(Debug, Clone)]
pub struct Console {
    entries: VecDeque<LogEntry>,
    capacity: usize,
}

impl Default for Console {
    fn default() -> Self {
        Self::new()
    }
}

impl Console {
    pub fn new() -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: DEFAULT_CAPACITY,
        }
    }

    #[cfg(test)]
    pub fn with_capacity(capacity: usize) -> Self {
        Self {
            entries: VecDeque::new(),
            capacity: capacity.max(1),
        }
    }

    pub fn push(&mut self, level: LogLevel, message: impl Into<String>, now: u64) -> LogEntry {
        let entry = LogEntry {
            ts_unix: now,
            level,
            message: message.into(),
        };
        if self.entries.len() >= self.capacity {
            self.entries.pop_front();
        }
        self.entries.push_back(entry.clone());
        entry
    }

    pub fn info(&mut self, message: impl Into<String>, now: u64) -> LogEntry {
        self.push(LogLevel::Info, message, now)
    }

    pub fn warn(&mut self, message: impl Into<String>, now: u64) -> LogEntry {
        self.push(LogLevel::Warn, message, now)
    }

    pub fn error(&mut self, message: impl Into<String>, now: u64) -> LogEntry {
        self.push(LogLevel::Error, message, now)
    }

    pub fn entries(&self) -> Vec<LogEntry> {
        self.entries.iter().cloned().collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn buffer_circular_respeta_capacidad() {
        let mut c = Console::with_capacity(3);
        c.info("uno", 1);
        c.warn("dos", 2);
        c.error("tres", 3);
        c.info("cuatro", 4);
        let e = c.entries();
        assert_eq!(e.len(), 3);
        assert_eq!(e[0].message, "dos");
        assert_eq!(e[2].message, "cuatro");
        assert_eq!(e[2].level, LogLevel::Info);
    }
}
