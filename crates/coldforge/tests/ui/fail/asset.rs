fn main() {
    let _ = coldforge::asset!("/no/such/file.png");
    let _ = coldforge::asset!("images/card.png");
    let _ = coldforge::asset!("/../Cargo.toml");
    let path = "/x.png";
    let _ = coldforge::asset!(path);
}
