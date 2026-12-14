# ADR 0001 · Avaliação da stack do núcleo

**Estado.** Proposta. A escolha final depende de benchmarks, compatibilidade e gate de produto.

| Área | Candidato | Alternativa e trade-off | Validação para decidir |
|---|---|---|---|
| Runtime e API | Rust, Tokio e Axum para controle de recursos, tipos e async | Go simplifica toolchain e recrutamento, com coleta de lixo. TypeScript agiliza integração web, com isolamento de execução separado. | Protótipo futuro do mesmo grafo em duas stacks caso requisito de latência ou manutenção seja decisivo |
| Editor | React/TypeScript e React Flow, componente para grafo com estado declarativo | Vue e bibliotecas de grafo são maduras. Canvas customizado aumenta controle e custo de acessibilidade. | Teclado, touch, leitor de tela, grandes grafos e licença de add-ons |
| Persistência | SQLite local e PostgreSQL distribuído | PostgreSQL único simplifica divergências semânticas, com custo operacional na instalação individual. Uma fila separada adiciona dependência antes de haver medições. | Locks, migrações, volume concorrente, backup e semântica da outbox |
| Plugins | WebAssembly com runtime por capacidades | RPC para subprocessos aproveita ecossistemas, com custo de latência e de política do SO. Plugins JS no mesmo processo expandem autoridade. | Fuzz defensivo de inputs, limites, cancelamento e avaliação de WASI |
| Ferramentas | MCP como adaptador externo a contrato interno menor | HTTP/OpenAPI oferece adoção ampla e exige política separada de descoberta e execução. | Schemas, autenticação, egress e reconciliação de catálogo |
| Hermes | Adapter Python isolado com contratos de sessão e toolset | Implementação própria dos comportamentos públicos reduz dependência upstream e amplia custo de paridade. | Gate por licença, versão suportada, protocolos e fronteira de isolamento |
| Telemetria | OpenTelemetry para exportação portável | Logs estruturados locais reduzem dependências no primeiro recorte. | Custo e cardinalidade em teste com redação e correlação |
| Inferência local | llama.cpp portável e MLX opcional em Apple Silicon | APIs hospedadas ampliam disponibilidade, com custo recorrente, latência e política de dados. | Fixar modelo, quantização, licença dos pesos, hardware e versões antes de comparar |

As licenças das dependências concretas serão verificadas por versão, feature flag, distribuição e plataforma antes de adoção. Escalabilidade permanece hipótese até validar volume, recuperação e overhead. [Plano](../architecture/validation.md)
