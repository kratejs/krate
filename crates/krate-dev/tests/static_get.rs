//! Static handler changes are visible in dev without stale generated files.
mod common;
use common::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn static_get_uses_only_listed_paths_and_reads_edited_dependencies() {
    if !prerequisites() {
        return;
    }
    let dir = project(&[
        (
            "src/pages/index.tsx",
            "export default function Page() { return <main>home</main> }",
        ),
        ("src/data.ts", "export const value = 'one'"),
        (
            "src/pages/(group)/[lang]/list.json/route.ts",
            r#"
            import { value } from '../../../../data';
            export const dynamic = 'force-static';
            export function generateStaticParams() { return [{lang:'en'}] }
            export function GET(_, {params}) {
                return Response.json({value, lang: params.lang}, {headers: {'Access-Control-Allow-Origin': '*'}});
            }
        "#,
        ),
    ]);
    let dev = Dev::start(dir.path(), false).await;
    let first = dev.get("/en/list.json").await;
    assert_eq!(first.status, 200, "{}", first.body);
    assert_eq!(first.header("access-control-allow-origin"), Some("*"));
    assert_eq!(first.header("content-type"), Some("application/json"));
    assert_eq!(first.body, r#"{"value":"one","lang":"en"}"#);
    assert_eq!(dev.get("/unlisted/list.json").await.status, 404);
    write(dir.path(), "src/data.ts", "export const value = 'two'");
    assert_eq!(
        dev.get("/en/list.json").await.body,
        r#"{"value":"two","lang":"en"}"#
    );
    dev.stop().await;
}
