export default function Form() {
  async function submit(data: FormData) {
    "use server";
    console.log(data);
  }
  const other = async () => {
    'use server'
    return 1;
  };
  return <form action={submit}>{String(other)}</form>;
}
