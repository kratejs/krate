//! Developer tooling: `krate fix`, Next.js/React migration codemods
//! (`migrate`), the structural JSX editor (`jsxedit`) and the MCP server
//! (`mcp`).

pub mod fix;
pub mod paths;

pub mod jsxedit;
pub mod mcp;
pub mod migrate;
pub mod typecheck;
