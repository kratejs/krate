export default { rewrites: [{ source: "/a", destination: "/b" }, { source: "/docs/:slug((?<=x)y)", destination: "/x" }] };
