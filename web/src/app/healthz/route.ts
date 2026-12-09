import { connection } from "next/server";

/** Liveness probe for the web container (does not depend on the daemon). */
export async function GET() {
  await connection();
  return Response.json({ status: "ok" });
}
