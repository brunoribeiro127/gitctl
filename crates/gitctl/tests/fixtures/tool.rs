//! A program that tests put in several folders. It prints the name of the folder it is in.

use std::env;

fn main() {
    let program = env::current_exe().expect("the program has a path");
    let folder = program.parent().and_then(|folder| folder.file_name());
    println!("{}", folder.expect("it is in a folder").display());
}
