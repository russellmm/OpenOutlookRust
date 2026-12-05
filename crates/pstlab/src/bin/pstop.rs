//! pstop <c|rs> <file.pst> <script>: runs one script with one engine and prints the log (one engine per process, so that each starts
//! its OPST_TEST_RANDOM stream from the seed).
fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() < 4 {
        eprintln!("usage: pstop <c|rs> <file.pst> <script>");
        std::process::exit(2);
    }
    for l in pstlab::run(&a[1], &a[2], &a[3]) {
        println!("{l}");
    }
}
