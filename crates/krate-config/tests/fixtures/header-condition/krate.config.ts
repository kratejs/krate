export default { headers: [{ source: "/a", headers: [{ key: "X-A", value: "1" }, { key: "x-a", value: "2" }] }, { source: "/:path*", headers: {}, has: [{ type: "cookie" }] }] };
