export default { rewrites: [{ source: "/:slug((?!compare$)[^/]+)", destination: "/p/:slug", missing: [{ type: "header", key: "x-skip", value: "(?<v>yes|no)" }] }] };
