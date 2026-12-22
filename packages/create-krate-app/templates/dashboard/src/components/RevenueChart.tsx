import { formatMoney } from "../lib/format";
import { axisTicks, type Month } from "../lib/stats";

/** Columns drawn with CSS. The numbers are in a table below for everyone. */
export default function RevenueChart({ months }: { months: Month[] }) {
  const ticks = axisTicks(Math.max(...months.map((month) => month.revenue)));
  const top = ticks[ticks.length - 1];
  const percent = (value: number) => `${(value / top) * 100}%`;
  const last = months.length - 1;

  return (
    <div>
      <div className="chart" aria-hidden="true">
        {ticks.map((tick) => (
          <div key={tick} className="chart-line" style={{ bottom: percent(tick) }}>
            <span>{formatMoney(tick)}</span>
          </div>
        ))}
        <div className="chart-columns">
          {months.map((month, i) => (
            <div key={month.name} className="chart-column">
              <div className="chart-bar" style={{ height: percent(month.revenue) }}>
                {i === last ? <span className="chart-value">{formatMoney(month.revenue)}</span> : null}
              </div>
              <span className="chart-tip">
                {month.name}
                <strong>{formatMoney(month.revenue)}</strong>
              </span>
              <span className="chart-label">{month.label}</span>
            </div>
          ))}
        </div>
      </div>
      <details className="chart-table">
        <summary>Show as a table</summary>
        <table>
          <caption className="sr-only">Monthly revenue</caption>
          <thead>
            <tr>
              <th scope="col">Month</th>
              <th scope="col">Revenue</th>
            </tr>
          </thead>
          <tbody>
            {months.map((month) => (
              <tr key={month.name}>
                <th scope="row">{month.name}</th>
                <td>{formatMoney(month.revenue)}</td>
              </tr>
            ))}
          </tbody>
        </table>
      </details>
    </div>
  );
}
