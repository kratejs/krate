export const config = { api: { bodyParser: { sizeLimit: '16b' } } };
export default function handler(req: any, res: any) {
  res.status(200).json({ body: req.body });
}
