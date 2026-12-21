//! Print the Blender node spec of `comp` lines on stdin (what kiln_rt.comp_graph builds).
//!   echo "comp g glare type=bloom" | cargo run -p kiln-bridge --example comp_spec
use std::io::Read;

fn main() {
    let mut src = String::new();
    std::io::stdin().read_to_string(&mut src).unwrap();
    match kiln_comp::Graph::parse(&src) {
        Ok(g) => println!("{}", kiln_bridge::comp::spec(&g)),
        Err(e) => {
            eprintln!("{} {} ({})", e.code, e.msg, e.hint);
            std::process::exit(1)
        }
    }
}
