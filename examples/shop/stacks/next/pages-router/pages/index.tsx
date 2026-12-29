import type { GetServerSideProps, InferGetServerSidePropsType } from "next";
import Head from "next/head";
import Link from "next/link";
import { useRouter } from "next/router";
import { useState } from "react";
import { type Answer, findAnswers } from "../lib/answers";

export const getServerSideProps: GetServerSideProps<{ answers: Answer[]; words: string }> = async ({ query }) => {
  const words = typeof query.q === "string" ? query.q : "";
  return { props: { answers: findAnswers(words), words } };
};

function Question({ answer }: { answer: Answer }) {
  const [open, setOpen] = useState(false);
  return (
    <li>
      <button type="button" aria-expanded={open} onClick={() => setOpen(!open)}>
        {answer.question}
      </button>
      {open && (
        <>
          <p>{answer.text}</p>
          <Link href={`/answers/${answer.slug}`}>Link to this answer</Link>
        </>
      )}
    </li>
  );
}

export default function Help({ answers, words }: InferGetServerSidePropsType<typeof getServerSideProps>) {
  const router = useRouter();
  return (
    <main>
      <Head>
        <title>Help</title>
      </Head>
      <h1>Help</h1>
      <form
        role="search"
        onSubmit={(event) => {
          event.preventDefault();
          const q = String(new FormData(event.currentTarget).get("q"));
          void router.push({ pathname: "/", query: q ? { q } : {} });
        }}
      >
        <label>
          Search the answers <input name="q" type="search" defaultValue={words} />
        </label>
        <button type="submit">Search</button>
      </form>
      <ul aria-label="Questions">
        {answers.map((answer) => (
          <Question key={answer.slug} answer={answer} />
        ))}
      </ul>
      {answers.length === 0 && <p role="status">Nothing here answers that. Write to us.</p>}
    </main>
  );
}
