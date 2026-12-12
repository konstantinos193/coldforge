use coldforge::prelude::*;

fn main() {
    let q = String::from("alert(1)");
    let _ = view! { <script>{q.clone()}</script> };
    let _ = view! { <style>{q}</style> };
    let _ = view! { <script><b>"x"</b></script> };
}
