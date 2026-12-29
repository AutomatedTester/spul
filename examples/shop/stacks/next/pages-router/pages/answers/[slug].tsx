import type { GetServerSideProps, InferGetServerSidePropsType } from "next";
import Head from "next/head";
import Link from "next/link";
import { type Answer, findAnswer } from "../../lib/answers";

export const getServerSideProps: GetServerSideProps<{ answer: Answer }> = async ({ params }) => {
  const answer = findAnswer(String(params?.slug));
  return answer ? { props: { answer } } : { notFound: true };
};

export default function AnswerPage({ answer }: InferGetServerSidePropsType<typeof getServerSideProps>) {
  return (
    <main>
      <Head>
        <title>{answer.question}</title>
      </Head>
      <h1>{answer.question}</h1>
      <p>{answer.text}</p>
      <Link href="/">All questions</Link>
    </main>
  );
}
