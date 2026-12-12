import type { Metadata } from "next";
import { Geist, Geist_Mono } from "next/font/google";
import Image from "next/image";

import { SiteNav } from "@/components/site-nav";
import { Separator } from "@/components/ui/separator";

import "./globals.css";

const geistSans = Geist({ variable: "--font-geist-sans", subsets: ["latin"] });
const geistMono = Geist_Mono({
  variable: "--font-geist-mono",
  subsets: ["latin"],
});

export const metadata: Metadata = {
  title: "Graftwood",
  description:
    "Revision control for AI workflows. Web interface for a Graftwood server.",
};

export default function RootLayout({ children }: LayoutProps<"/">) {
  return (
    <html
      lang="en"
      className={`${geistSans.variable} ${geistMono.variable} h-full antialiased`}
    >
      <body className="flex min-h-screen flex-col">
        <header className="flex h-14 items-center gap-2 px-4">
          <Image
            src="/brand/graftwood-icon.png"
            alt=""
            width={28}
            height={28}
            priority
          />
          <span className="font-heading text-base font-semibold tracking-tight">
            Graftwood
          </span>
        </header>
        <Separator />
        <div className="flex flex-1 flex-col md:flex-row">
          <aside className="border-b md:w-56 md:border-r md:border-b-0">
            <SiteNav />
          </aside>
          <main className="flex-1 p-6">{children}</main>
        </div>
      </body>
    </html>
  );
}
