use coldforge::prelude::*;

fn main() {
    let src = "recharts:LineChart";
    let when = "visible";
    let _ = view! { <JsIsland src={src} /> };
    let _ = view! { <JsIsland props={1} /> };
    let _ = view! { <JsIsland src="/abs/Chart.jsx" /> };
    let _ = view! { <JsIsland src="recharts:Line-Chart" /> };
    let _ = view! { <JsIsland src="recharts" load="later" /> };
    let _ = view! { <JsIsland src="recharts" load={when} /> };
}
