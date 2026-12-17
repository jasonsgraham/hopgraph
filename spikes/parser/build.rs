//! Generates the lalrpop parser (candidate 2) from src/cypher.lalrpop.

fn main() {
    #[cfg(feature = "lalr")]
    lalrpop::process_src().expect("src/cypher.lalrpop");
}
