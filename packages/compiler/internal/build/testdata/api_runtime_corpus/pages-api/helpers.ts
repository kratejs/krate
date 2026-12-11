export default function handler(req: any, res: any) {
  res.status(200).json({ method: req.method, query: req.query, cookies: req.cookies, body: req.body === undefined ? null : req.body });
}
