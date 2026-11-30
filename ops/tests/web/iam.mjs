import { createServer } from "node:http";

createServer((request, response) => {
  const known = request.url === "/iam/.well-known/jwks.json";
  response.writeHead(known ? 200 : 404, { "Content-Type": "application/json" });
  response.end(JSON.stringify(known ? { keys: [] } : { error: "fixture_not_found" }));
}).listen(8080, "0.0.0.0");
