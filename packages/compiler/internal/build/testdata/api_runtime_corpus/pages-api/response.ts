export default function handler(req: any, res: any) {
  const kind = req.query.kind;
  if (kind === 'redirect') return res.redirect('/next');
  if (kind === 'redirect-301') return res.redirect(301, '/moved');
  if (kind === 'text') return res.status(201).send('created');
  if (kind === 'object') return res.send({ ok: true });
  if (kind === 'empty') return res.status(204).send('ignored');
  res.setHeader('X-Custom', 'yes').status(202).json([1, 2]);
}
