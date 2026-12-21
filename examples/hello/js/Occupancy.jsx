// The occupancy chart on `/rooms/{id}`: a Recharts bar chart, mounted by `<JsIsland>` over the
// table the server rendered. Recharts is a React library; Coldforge bundles it with Preact
// (`react` is aliased to `preact/compat`).
import { Bar, BarChart, CartesianGrid, ResponsiveContainer, Tooltip, XAxis, YAxis } from "recharts";
import "./occupancy.css";

export default function Occupancy({ room, weeks, emit }) {
  return (
    <figure class="occupancy-chart" aria-label={`Occupancy of ${room}, by week`}>
      <ResponsiveContainer width="100%" height={220}>
        <BarChart data={weeks} margin={{ top: 8, right: 8, bottom: 0, left: -16 }}>
          <CartesianGrid strokeDasharray="3 3" vertical={false} />
          <XAxis dataKey="week" />
          <YAxis unit="%" domain={[0, 100]} />
          <Tooltip formatter={(value) => [`${value}%`, "Booked"]} />
          <Bar
            dataKey="percent"
            fill="#3b6ea5"
            isAnimationActive={false}
            onClick={(week) => emit("occupancy-week", { week: week.week, percent: week.percent })}
          />
        </BarChart>
      </ResponsiveContainer>
    </figure>
  );
}
