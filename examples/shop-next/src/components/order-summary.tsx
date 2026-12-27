import { money } from "@/lib/format";
import type { Totals } from "@/lib/pricing";

interface Props {
  totals: Totals;
  discountCode: string | null;
}

export function OrderSummary({ totals, discountCode }: Props) {
  return (
    <table className="w-full tabular-nums">
      <caption className="pb-3 text-left font-display text-xl font-bold">
        Order summary
      </caption>
      <tbody>
        <Row label="Subtotal" amount={money(totals.subtotal)} />
        {totals.discountPercent !== null && (
          <Row
            label={`Discount ${discountCode} (${totals.discountPercent}%)`}
            amount={`−${money(totals.discount)}`}
          />
        )}
        <Row label="VAT" amount={money(totals.vat)} />
        <Row label="Total" amount={money(totals.total)} strong />
      </tbody>
    </table>
  );
}

function Row({
  label,
  amount,
  strong = false,
}: {
  label: string;
  amount: string;
  strong?: boolean;
}) {
  return (
    <tr
      className={
        strong ? "border-t-2 border-ink text-lg font-bold" : "text-ink/80"
      }
    >
      <th scope="row" className="py-1.5 pr-4 text-left font-[inherit]">
        {label}
      </th>
      <td className="py-1.5 text-right">{amount}</td>
    </tr>
  );
}
