export default function Failed({ error }: any) {
  return <p id="error">{error.message}</p>;
}
