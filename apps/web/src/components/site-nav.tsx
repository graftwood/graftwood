"use client";

import Link from "next/link";
import { usePathname } from "next/navigation";

import { buttonVariants } from "@/components/ui/button";
import { cn } from "@/lib/utils";

const ENTRIES = [{ label: "Overview", href: "/" }];

export function SiteNav() {
  const pathname = usePathname();
  return (
    <nav aria-label="Main" className="flex flex-col gap-1 p-3">
      {ENTRIES.map(({ label, href }) => {
        const current = pathname === href;
        return (
          <Link
            key={href}
            href={href}
            aria-current={current ? "page" : undefined}
            className={cn(
              buttonVariants({ variant: current ? "secondary" : "ghost" }),
              "h-9 justify-start px-3",
            )}
          >
            {label}
          </Link>
        );
      })}
    </nav>
  );
}
