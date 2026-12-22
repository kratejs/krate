// Fixed language and time zone, so the server and the browser agree.
const dollars = new Intl.NumberFormat("en-US", { style: "currency", currency: "USD", maximumFractionDigits: 0 });
const day = new Intl.DateTimeFormat("en-US", { year: "numeric", month: "short", day: "numeric", timeZone: "UTC" });

export const formatMoney = (value: number) => dollars.format(value);
export const formatDate = (iso: string) => day.format(new Date(iso));
export const capitalize = (word: string) => word.charAt(0).toUpperCase() + word.slice(1);
