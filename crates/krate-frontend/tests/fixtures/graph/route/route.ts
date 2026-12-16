export async function GET() { return new Response("ok"); }
const POST = async () => new Response("posted");
export { POST };
