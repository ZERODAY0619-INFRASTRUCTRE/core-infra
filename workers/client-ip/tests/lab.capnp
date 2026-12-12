using Workerd = import "/workerd/workerd.capnp";

# The external service has no Internet fallback. The test provides loopback ports.
const config :Workerd.Config = (
  services = [
    (name = "edge", worker = (
      compatibilityDate = "2026-12-08",
      modules = [
        (name = "index.js", esModule = embed "../build/index.js"),
        (name = "index_bg.wasm", wasm = embed "../build/index_bg.wasm")
      ],
      bindings = [
        (name = "PUBLIC_HOST", text = "edge.example.invalid"),
        (name = "ORIGIN_TOKEN", fromEnvironment = "LAB_TOKEN")
      ],
      globalOutbound = "origin"
    )),
    (name = "origin", external = (http = ()))
  ],
  sockets = [(name = "local", http = (style = proxy), service = "edge")]
);
