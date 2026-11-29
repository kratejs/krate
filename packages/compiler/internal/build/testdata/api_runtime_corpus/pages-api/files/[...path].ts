export default function handler(req: any, res: any) {
  res.status(200).json({ path: req.query.path });
}
