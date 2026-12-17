function Field({tag, children}) {
  const Tag = tag || 'span';
  return <Tag id="tag">{children}</Tag>;
}
export default function Page() { return <Field tag="button">text</Field>; }
