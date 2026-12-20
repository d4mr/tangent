// Canonical React Email components. Keep the waitlist snapshot in sync (README.md).
import { Body, Button, Container, Head, Heading, Hr, Html, Img, Preview, Section, Text } from "@react-email/components";
import type { ReactNode } from "react";

const ink = "#232840";
const blue = "#4750be";
const font = '-apple-system,BlinkMacSystemFont,"Segoe UI",Helvetica,Arial,sans-serif';

interface Props {
  preview: string;
  title: string;
  reason: string;
  children: ReactNode;
  footer?: ReactNode;
}

export function Frame({ preview, title, reason, children, footer }: Props) {
  return (
    <Html lang="en">
      <Head>
        <meta name="color-scheme" content="light dark" />
        <meta name="supported-color-schemes" content="light dark" />
        <style>{`
          @media (prefers-color-scheme: dark) {
            .paper { background-color:#191c2d !important }
            .card { background-color:#262b43 !important }
            .ink { color:#fbfaf6 !important }
            .muted { color:#c4c8df !important }
            .rule { border-color:#4d546f !important }
            .digits { background-color:#373e66 !important; color:#f2f1ff !important }
            .action { background-color:#bfc3ff !important; color:#191c2d !important }
          }
          a:active { opacity:0.8 }
          .action:hover { text-decoration:underline !important }
          a:focus { outline:3px solid #858dea; outline-offset:3px }
        `}</style>
      </Head>
      <Preview>{preview}</Preview>
      <Body className="paper" style={{ margin: 0, backgroundColor: "#f7f3eb", fontFamily: font }}>
        <Section style={{ padding: "24px 12px" }}>
          <Container className="card" style={{ maxWidth: "520px", backgroundColor: "#fffefa", borderRadius: 20 }}>
            <Section style={{ padding: "28px 24px 24px", tableLayout: "fixed", overflowWrap: "anywhere", wordBreak: "break-word" }}>
              <Text className="ink" style={{ color: ink, fontSize: 22, lineHeight: "36px", margin: 0, letterSpacing: "-0.8px", fontWeight: 700 }}>
                {/* The adjacent wordmark names the sender even with remote images off. */}
                <Img src="https://tangent.place/favicon-96x96.png" alt="" width="36" height="36" fetchPriority="low"
                  style={{ display: "inline-block", verticalAlign: "middle", width: "auto", height: "auto", maxWidth: 36, marginRight: 9 }} />
                <span style={{ verticalAlign: "middle" }}>Tangent</span>
              </Text>
              <Heading className="ink" style={{ color: ink, margin: "30px 0 16px", fontSize: 28, lineHeight: "33px", letterSpacing: "-0.9px" }}>
                {title}
              </Heading>
              {children}
              <Hr className="rule" style={{ borderColor: "#dfdedc", margin: "26px 0 16px" }} />
              <Text className="muted" style={{ color: "#5c6076", margin: 0, fontSize: 14, lineHeight: "21px" }}>
                {reason}
              </Text>
              {footer}
            </Section>
          </Container>
        </Section>
      </Body>
    </Html>
  );
}

export function Paragraph({ children }: { children: ReactNode }) {
  return <Text className="ink" style={{ color: ink, fontSize: 16, lineHeight: "25px", margin: "0 0 16px" }}>{children}</Text>;
}

export function Code({ digits }: { digits: string }) {
  return (
    <Text className="digits" dir="ltr" style={{
      margin: "20px 0", padding: "14px 0", backgroundColor: "#edeeff", color: blue, borderRadius: 12,
      fontFamily: 'Menlo,Consolas,"Courier New",monospace', fontSize: 30, lineHeight: "40px", fontWeight: 700,
      textAlign: "center", letterSpacing: "3px", whiteSpace: "nowrap", userSelect: "all",
    }}>{digits}</Text>
  );
}

export function Action({ href, children }: { href: string; children: ReactNode }) {
  return (
    <Button className="action" href={href} style={{
      backgroundColor: blue, color: "#ffffff", borderRadius: 24, padding: "13px 22px", margin: "4px 0 16px",
      fontSize: 16, fontWeight: 600, textDecoration: "none", cursor: "pointer",
    }}>{children}</Button>
  );
}
