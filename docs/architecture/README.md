# Arquitetura proposta do Reddington

O primeiro recorte é um workflow versionado com gatilho manual, transformação declarativa e persistência local. A interface web usa a mesma API de entrada e consulta que clientes programáticos. Editor, runtime e política compartilham contrato de dados. Implementação do produto depende do gate humano.

```mermaid
flowchart LR
    UI[Editor web] --> API[API e autorização]
    Gateways[Gateways e agenda] --> API
    API --> DB[(Definições, execuções e outbox)]
    DB --> Runtime[Runtime e workers]
    Runtime --> Policy[Política e aprovações]
    Policy --> Executors[Executores isolados]
    Executors --> Adapters[Modelos, MCP e conectores]
    Runtime --> Telemetry[Logs, métricas e traces]
```

## Contratos iniciais

- **Workflow.** Definição declarativa com schema versionado, IDs de portas e nós, tipos de entrada e saída, validação de grafo, destinos explícitos de erro e versão fixa por execução. Iteração explícita vive em operador controlado com limites. A interface do editor usa a identidade visual própria registrada no repositório.
- **Execução.** Estado durável antes de efeitos. Eventos de estado e outbox na mesma transação quando usam o mesmo DB. Identidade da execução e versão vão em cada mensagem. Controles de retry e reconciliação distinguem efeitos idempotentes e efeitos cujo resultado ficou desconhecido. O contrato de cada adaptador declara se possui idempotência; efetividade de exactly-once depende também do destino.
- **Ferramentas.** A autorização valida o principal, recurso, schema, escopo, orçamento e, quando aplicável, aprovação vinculada ao payload. Entrada de modelos, browser, APIs e memória não eleva autoridade. Quotas e isolamento são aplicados pelo executor.
- **Agentes.** Identidade, modelo, ferramentas, memória e contexto são configuráveis separadamente. Turnos por sessão têm estado e recibos. A compressão preserva origem e limites. SOUL.md, AGENTS.md e SKILL.md entram em níveis de confiança documentados. Atualizações aprendidas passam por revisão e versionamento.
- **Implantação.** Instância individual com SQLite e workers locais. Para distribuição, projeto posterior com PostgreSQL, coordenação, leases, armazenamento de artefato e serviços isolados. O protocolo do runtime preserva transições e observabilidade nos dois modos.

## Dependências de entrega

| Pré-requisito | Capacidades que habilita | Evidência de aceite |
|---|---|---|
| Especificação da IR e do ciclo de execução | Editor, API e gatilho manual | Validar fixture tipada de ponta a ponta e round-trip |
| Runtime e store transacional | Agenda, webhooks, espera e recuperação | Exercício de crash, cancelamento, reentrega e histórico |
| Identidade, política e ambiente isolado | Ferramentas, plugins, MCP, conectores e aprovação | Negativas de escopo, limite de recursos e efeitos autorizados |
| Sessões, contextos e recibos de agentes | Memória, skills, subagentes e perfis | Recuperação durável com isolamento e trace por turno |
| Agenda e contratos de trabalho | Objetivos, Kanban e multiagente | Pré-requisitos e orçamento respeitados com restart |
| Protocolo de armazenamento e eventos | Workers distribuídos e coordenação | Mesma semântica sob falhas em backend distribuído |
| Instrumentação e amostras fixas | Escala, otimização e inferência local | Execuções e medições reprodutíveis com hardware anotado |

[ADR de stack](../decisions/0001-candidate-stack.md) · [ADR do RADES](../decisions/0002-rades-sqlite.md) · [Identidade visual](../../branding/README.md)

A comparação de filas da Continuidade 002 mediu três substratos locais e manteve a fila SQLite integrada como hipótese inicial. Os cenários distribuídos precisam de medições sob concorrência e durabilidade equivalentes antes de justificar Redis ou JetStream como dependência. [ADR 0003](../decisions/0003-execution-queue-comparison.md)

O núcleo da Fase 1 explicita os contratos independentes de armazenamento, filas, eventos e execução, com o editor consumindo o formato versionado. [ADR 0004](../decisions/0004-runtime-contracts.md) · [Especificação](../phase-1/core-spec.md)
