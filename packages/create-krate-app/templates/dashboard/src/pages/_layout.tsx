import { ThemeScript } from "@krate/components";
import "../styles/global.css";

export default function RootLayout({ children }: { children: any }) {
  return (
    <>
      <Head>
        <link rel="icon" href="/favicon.svg" />
        <meta name="robots" content="noindex" />
      </Head>
      <ThemeScript />
      {children}
    </>
  );
}
