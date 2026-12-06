//! pstop <file.pst> <script>: runs one operation script with the PST engine (`openpst-rs`) and prints the log.
//! (`pstop rs <file> <script>`, the form from when there were two engines, still works.)
fn main() {
    let mut a: Vec<String> = std::env::args().skip(1).collect();
    if a.first().map(String::as_str) == Some("rs") {
        a.remove(0);
    }
    if a.len() < 2 {
        eprintln!("usage: pstop <file.pst> <script>");
        std::process::exit(2);
    }
    for l in pstlab::run(&a[0], &a[1]) {
        println!("{l}");
    }
}
