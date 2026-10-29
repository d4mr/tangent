//! The agent endpoint's modules, compiled by path so the fuzzers need not build
//! the browser chrome. They refer to each other through `super::`, which these
//! paths preserve.

pub mod agent;
