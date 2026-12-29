import { createServer } from "node:http";

const page = `<!doctype html>
<html lang="en">
  <title>Hello</title>
  <button>Greet</button>
  <h1>Nobody has said hello</h1>
  <script type="module">
    document.querySelector("button").onclick = async () => {
      const greeting = await fetch("/greeting");
      document.querySelector("h1").textContent = await greeting.text();
    };
  </script>
</html>`;

createServer((request, response) => {
  if (request.url === "/greeting") {
    response.end("Hello from the server");
    return;
  }
  response.setHeader("content-type", "text/html");
  response.end(page);
}).listen(Number(process.env.PORT));
