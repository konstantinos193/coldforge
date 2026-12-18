use coldforge::prelude::*;

#[derive(serde::Serialize)]
struct Day {
    day: &'static str,
    booked: u32,
}

fn main() {
    let days = vec![Day { day: "Mon", booked: 3 }];
    let html = view! {
        <JsIsland src="./js/Chart.jsx:Occupancy" props={days} load="visible" class="chart">
            <p>"3 booked on Monday"</p>
        </JsIsland>
        <JsIsland src="@scope/picker" />
    }
    .into_html();
    assert!(html.contains("data-cf-js=\"./js/Chart.jsx:Occupancy\""));
    assert!(html.contains("data-cf-js=\"@scope/picker\""));
}
