#[cfg(not(target_family = "wasm"))]
fn main() {
    let big = format!("<r>{}</r>", (0..20000).map(|i| format!("<i n=\"{i}\">item {i}</i>")).collect::<String>());
    for _ in 0..3 {
        let t = std::time::Instant::now();
        let r = urdr_wasm::xquery("sum(//i/@n), count(//i[contains(., \"99\")])", &big, 0.0, 0).unwrap();
        println!("{r} {:?}", t.elapsed());
    }
    let t = std::time::Instant::now();
    let r = urdr_wasm::xquery("declare function local:f($n) { if ($n = 0) then 0 else 1 + local:f($n - 1) }; local:f(190)", "", 0.0, 0);
    println!("{r:?} {:?}", t.elapsed());
}
#[cfg(target_family = "wasm")] fn main() {}
