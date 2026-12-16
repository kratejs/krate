export const config = { streaming: true, ssr: false, isr: true, revalidate: 30, dynamicParams: false, lang: "fr" };
export const revalidate = 60 * 60;
export const dynamic = "force-static";
export const dynamicParams = true;
export const runtime = "edge";
export const fetchCache = "force-no-store";
export const preferredRegion = ["iad1", "sfo1"];
export const maxDuration = 30;
export const lang = "de";
export async function generateStaticParams() { return [{ slug: "a" }]; }
export const metadata = { title: "Home", description: "d" };
export const viewport = { themeColor: "#000" };
export function generateViewport() { return {}; }
export default function Page() { return <main />; }
