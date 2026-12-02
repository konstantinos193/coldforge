use coldforge::prelude::*;

#[component]
fn Unknown(#[prop(unknown)] title: String) {}

#[component]
fn Duplicate(#[prop(optional, default = 1)] count: u32) {}

#[component]
fn Reserved(__cf_marker: String) {}

fn main() {}
