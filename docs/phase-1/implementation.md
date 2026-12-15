# Fase 1 · primeiro incremento local

A implementação começou depois da qualificação da Fase 0 no commit `9b72173d9ba2e81c5564c3f5c0c2bf565da1603c`, com CI aprovado e a autorização condicionada do proprietário. O PR permanece em rascunho. [Gate técnico](../../audit/continuity-003.md) · [CI da Fase 0](https://github.com/gasparcsneto/Reddington/actions/runs/49410670287)

## Caminho de uso

Execute `cargo run --locked` e acesse `http://127.0.0.1:3217`. Crie um workflow, movimente nós, escolha o predecessor, configure campos e salve uma revisão. O executor local aceita um JSON inicial, persiste checkpoints e mostra resultados e eventos via SSE. A aba lateral recupera runs persistidos. Cancelamento invalida os leases ativos e replay cria um run novo na revisão original. O frontend usa o logotipo oficial sem alterar o arquivo.

| Superfície | Evidência do incremento |
|---|---|
| Contratos Rust e grafo | IR v1 independente, gatilho manual, transformação estática, fan-out e validação de conexões. Publicação com expectativa de revisão. |
| SQLite e durabilidade | Revisões imutáveis, migrations, fila, lease e heartbeat, fencing, reabertura de banco, retentativas limitadas, dead letter, chave idempotente e outbox de eventos por sequência. |
| API e editor | Armazenamento, workflows e runs, SSE com Last-Event-ID, histórico, cancelamento, replay de revisão fixa e contadores locais. |
| Agente, memória e ferramentas | Provider determinístico, turnos idempotentes por perfil e sessão, memória por chave e ferramentas puras do plugin compilado `core`. |
| Hermes | Client de handshake ACP v1 por stdin/stdout, validado com o snapshot fixado em processo externo, sem executar prompt ou autenticar provedor. |
| Processos e operação | Workers externos opcionais no mesmo host. Teste com 20 runs persistidos, dois processos e retomada do serviço após parar workers. |

### API local e papéis de execução

- `GET/POST /api/workflows`, `GET /api/workflows/{id}` e `GET /api/workflows/{id}/runs`.
- `POST /api/runs`, `GET /api/runs/{id}`, `POST /api/runs/{id}/cancel` e `POST /api/runs/{id}/replay`.
- `GET /api/runs/{id}/events`, `GET /api/runs/{id}/stream` e `GET /api/status`.
- `GET/POST /api/agents/{profile}/{session}/turns`, `GET/PUT/DELETE /api/memory/{profile}/{key}` e `GET /api/tools`.

Use `REDDINGTON_WORKER=external` no servidor e `cargo run --locked -- worker` em outro processo no **mesmo host**, com os mesmos valores de `REDDINGTON_DB`. SQLite é a autoridade compartilhada. O teste distribui o trabalho entre processos separados sem exigir servidor Redis, PostgreSQL, JetStream ou arquivo remoto. O evento de claim registra o worker. A recuperação de lease é exercitada pelos testes de armazenamento.

Para negociar com Hermes, `reddington hermes-handshake request` produz o frame ACP `initialize`. Envie o frame ao stdin do processo Hermes separado. A resposta de uma linha é validada por `reddington hermes-handshake response`, que projeta apenas versão e capacidades conhecidas. O checkout v1.0.3 fixado pode declarar sua versão de fallback `0.0.0` no wire, pois vem do snapshot. [Resultado observado](evidence/hermes-acp.json)

### Verificação e limites

O Chromium confirmou edição e movimento, persistência de revisão, API, SSE com replay de cursor, cancelamento/replay pela camada de execução, visualização de saída, guard de origem, viewport estreito e reabertura após reinício do servidor. A primeira execução da suíte detectou encerramento antecipado do SSE quando uma consulta intermediária já via o run terminal. O fechamento do stream agora aguarda o evento terminal e a repetição passou.

Os testes Rust cobrem estado, migração, duas conexões concorrentes, fencing, limites, idempotência, rollback de transições por race, histórico, memória, validação de ferramentas e ACP. O caso multi-processo mediu execução e recuperação local. Repetir com `cargo test --locked`, `python3 -m unittest discover -s tests -v`, `python3 tests/process_smoke.py` e, com Chromium e Playwright instalados, `python3 tests/browser_smoke.py`. [Aceitação técnica](durability.md)

A API é local e de operador único. Perfil tem escopo lógico; memória apagada do catálogo pode continuar no recibo histórico de um turno anterior. O agente determinístico testa contratos, sem provedor LLM nem contagem de tokens. Plugins dinâmicos, modelos reais, isolamento para efeitos externos, autenticação multiusuário, compensação e distribuição multi-host exigem outra etapa com seus próprios critérios. O teste ACP cobre inicialização e negociação, enquanto sessões, prompts e chamadas de ferramenta pelo adaptador permanecem pendentes. As metas de desempenho do produto estão propostas e devem ser acompanhadas de um benchmark com hardware e build registrados.

### Retomada de dados e medição inicial

`cargo run --locked -- backup /path/to/new.sqlite` cria um snapshot consistente do banco configurado em `REDDINGTON_DB`. `cargo run --locked -- verify-backup /path/to/new.sqlite` verifica esquema e integridade. Para uma restauração local, inicie uma instância com `REDDINGTON_DB` apontando para a cópia verificada. A criação usa arquivo temporário restrito e publica a cópia sem sobrescrever arquivo existente. A partir do esquema v11, o backup marca concessões de memória como revogadas na cópia antes de publicá-la. [Compartilhamento e recuperação](profile-memory-sharing-store.md)

Uma medição local no build debug anterior ao subcomando de backup, com um cliente, SQLite WAL, 30 aquecimentos e 600 runs lineares de 20 nós, obteve medianas de p95 de **2,49 ms na submissão** e **73,13 ms até observar o terminal**. O processo tinha cinco CPUs visíveis e o cliente verificava o estado a cada 10 ms. Esses são dados exploratórios do caminho local e não qualificam a meta em ambiente limitado a duas CPUs ou o modo distribuído. [Dados por rodada](evidence/local-performance.json)
