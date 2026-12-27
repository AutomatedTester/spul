import {
  Body,
  Column,
  Container,
  Head,
  Heading,
  Hr,
  Html,
  Preview,
  Row,
  Section,
  Text,
} from "react-email";

import { date, money } from "@/lib/format";

interface ReceiptProps {
  order: {
    number: number;
    placedAt: Date;
    lines: { sku: string; name: string; price: number; quantity: number }[];
    subtotal: number;
    discountCode: string | null;
    discount: number;
    vat: number;
    total: number;
    paidWith: string;
    deliveryName: string;
    deliveryAddress: string;
    deliveryTown: string;
    deliveryPostcode: string;
  };
}

export function Receipt({ order }: ReceiptProps) {
  return (
    <Html lang="en-GB">
      <Head />
      <Preview>
        {`Order ${order.number}, ${money(order.total)}. Thank you.`}
      </Preview>
      <Body style={body}>
        <Container style={container}>
          <Heading style={heading}>Your receipt</Heading>
          <Text>
            Order {order.number}, placed on {date(order.placedAt)}.
          </Text>
          <Hr />
          <Section>
            {order.lines.map((line) => (
              <Amount
                key={line.sku}
                label={`${line.quantity} × ${line.name}`}
                amount={money(line.price * line.quantity)}
              />
            ))}
          </Section>
          <Hr />
          <Section>
            <Amount label="Subtotal" amount={money(order.subtotal)} />
            {order.discount > 0 && (
              <Amount
                label={`Discount ${order.discountCode}`}
                amount={`−${money(order.discount)}`}
              />
            )}
            <Amount label="VAT" amount={money(order.vat)} />
            <Amount label="Total" amount={money(order.total)} />
          </Section>
          <Text>
            Paid with {order.paidWith}. We will send it to {order.deliveryName},{" "}
            {order.deliveryAddress}, {order.deliveryTown},{" "}
            {order.deliveryPostcode}.
          </Text>
        </Container>
      </Body>
    </Html>
  );
}

function Amount({ label, amount }: { label: string; amount: string }) {
  return (
    <Row>
      <Column>{label}</Column>
      <Column align="right">{amount}</Column>
    </Row>
  );
}

const body = {
  backgroundColor: "#eaeef4",
  color: "#16213a",
  fontFamily: "Helvetica, Arial, sans-serif",
};
const container = {
  backgroundColor: "#ffffff",
  borderTop: "6px solid #1d3fbb",
  margin: "24px auto",
  padding: "24px",
};
const heading = { fontSize: "24px", margin: "0" };
