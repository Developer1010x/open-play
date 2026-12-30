//! `openplay-nekodrop-plugin`: see the library for what it does.
//!
//! NekoDrop starts it with `--address`, `--name`, `--folder`, `--prefix` and
//! `--data`. None of them is read: the plugin needs no address, receives no
//! file and writes none.

#![forbid(unsafe_code)]

use std::io::{stdin, stdout, BufReader};

fn main() {
    openplay_nekodrop_plugin::run(BufReader::new(stdin()), stdout());
}
