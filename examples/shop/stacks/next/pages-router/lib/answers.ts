export interface Answer {
  slug: string;
  question: string;
  text: string;
}

const answers: Answer[] = [
  { slug: "delivery", question: "When will my order arrive?", text: "Within three working days. We send an email when it leaves." },
  { slug: "returns", question: "How do I send something back?", text: "Write to us within 30 days, and we send a label." },
  { slug: "breakage", question: "What if something arrives broken?", text: "Send us a photo, and a new one is on its way." },
];

export function findAnswers(words: string): Answer[] {
  const wanted = words.trim().toLowerCase();
  return answers.filter((a) => `${a.question} ${a.text}`.toLowerCase().includes(wanted));
}

export function findAnswer(slug: string): Answer | undefined {
  return answers.find((a) => a.slug === slug);
}
