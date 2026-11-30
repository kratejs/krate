export const config = { api: { bodyParser: false } };
export default function handler(req: any, res: any) {
  let raw = '';
  req.on('data', (c: any) => { raw += String(c); });
  req.on('end', () => { res.status(200).json({ unread: req.body === undefined, raw }); });
}
