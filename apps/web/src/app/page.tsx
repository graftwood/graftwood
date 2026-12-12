import { Suspense } from "react";

import { Badge } from "@/components/ui/badge";
import {
  Card,
  CardAction,
  CardContent,
  CardDescription,
  CardHeader,
  CardTitle,
} from "@/components/ui/card";
import { Separator } from "@/components/ui/separator";
import { probeVersion } from "@/lib/server";

function Row({ label, value }: { label: string; value: string }) {
  return (
    <div className="flex flex-col gap-1 sm:flex-row sm:justify-between sm:gap-4">
      <dt className="text-muted-foreground">{label}</dt>
      <dd className="font-mono break-all sm:text-right">{value}</dd>
    </div>
  );
}

function Rows({ rows }: { rows: [string, string][] }) {
  return (
    <dl className="flex flex-col gap-3 text-sm">
      {rows.map(([label, value], i) => (
        <div key={label} className="flex flex-col gap-3">
          {i > 0 && <Separator />}
          <Row label={label} value={value} />
        </div>
      ))}
    </dl>
  );
}

function StatusFallback() {
  return (
    <Card aria-busy="true">
      <CardHeader>
        <CardTitle>Server</CardTitle>
        <CardDescription>
          Checking the connection to graftwood-server.
        </CardDescription>
      </CardHeader>
    </Card>
  );
}

async function ServerStatus() {
  const probe = await probeVersion();
  const connected = probe.status === "connected";
  return (
    <Card>
      <CardHeader>
        <CardTitle>Server</CardTitle>
        <CardDescription>
          The graftwood-server this interface talks to.
        </CardDescription>
        <CardAction>
          <Badge variant={connected ? "default" : "destructive"}>
            {connected ? "Connected" : "Unreachable"}
          </Badge>
        </CardAction>
      </CardHeader>
      <CardContent>
        {probe.status === "connected" ? (
          <Rows
            rows={[
              ["Server version", probe.version.server_version],
              [
                "Protocol version",
                `${probe.version.protocol_version[0]}.${probe.version.protocol_version[1]}`,
              ],
              ["Server URL", probe.url],
            ]}
          />
        ) : (
          <div className="flex flex-col gap-3">
            <div role="alert">
              <p className="font-medium">Graftwood could not reach the server.</p>
              <p className="text-sm text-muted-foreground">
                Start <code className="font-mono">graftwood-server</code>, or
                set <code className="font-mono">GRAFTWOOD_SERVER_URL</code> to
                the address it listens on, then reload the page.
              </p>
            </div>
            <Separator />
            <Rows
              rows={[
                ["Server URL", probe.url],
                ["Reason", probe.reason],
              ]}
            />
          </div>
        )}
      </CardContent>
    </Card>
  );
}

export default function OverviewPage() {
  return (
    <div className="mx-auto flex w-full max-w-2xl flex-col gap-6">
      <div>
        <h1 className="font-heading text-2xl font-semibold tracking-tight">
          Overview
        </h1>
        <p className="text-muted-foreground">
          Connection status of the Graftwood server.
        </p>
      </div>
      <Suspense fallback={<StatusFallback />}>
        <ServerStatus />
      </Suspense>
    </div>
  );
}
