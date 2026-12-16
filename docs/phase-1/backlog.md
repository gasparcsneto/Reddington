# Fase 1 · plano incremental

| Sequência | Depende de | Entrega | Verificação de saída |
|---|---|---|---|
| F1-CORE | CI da Fase 0 e gate técnico de licença | IR v1, contracts Rust, validação e operações puras | Documento próprio válido, testes negativos do grafo e valores determinísticos |
| F1-STORE | CORE | SQLite, revisões, fila local, eventos e checkpoints | Duas conexões disputam claim, lease antigo perde fencing e restart reaproveita checkpoint |
| F1-WEB | STORE | API local e editor original com marca oficial | Criar, salvar, rodar e inspecionar no navegador a partir de DB novo |
| F1-LIFECYCLE | WEB | Observabilidade local, cursores, replay de revisão, cancelamento e recuperação instrumentada | Reexecução controlada e falhas sintéticas com eventos e sem perda de estado |
| F1-AGENT | LIFECYCLE | Agente mínimo com provider simulado e configuração explícita | Turnos reproduzíveis, política e limites sem rede nem credenciais |
| F1-MEMORY | AGENT | Contexto e memória persistente por perfil | Isolamento entre perfis, limites e recuperação |
| F1-MEMORY-RETENTION | MEMORY | Prazo por nota, exclusão e coleta limitada | Migração compatível, fronteira de expiração e recibos isolados [Contrato](profile-memory-retention.md) |
| F1-TOOLS | MEMORY | Descoberta e execução por capacidades, aprovação e plugin isolado | Permissão explícita, recusa fora de escopo e recibos |
| F1-HERMES | TOOLS e revisão de distribuição | Adaptador opcional por protocolo ou subprocesso | Contract tests com fixture local, mapa por arquivo e licenças antes de qualquer reutilização |
| F1-DIST | LIFECYCLE e benchmarks equivalentes | Execução multi-host opcional | Protocolo de leases, backpressure e reconciliação reproduzidos com backend substituto. [Contrato e critérios](distributed-queue-contract.md) · [Plano do adaptador](../decisions/0032-optional-postgres-queue-adapter.md) |
| F1-OPS | Ferramentas ou distribuição | Compensação, segurança de implantação e observabilidade integrada | Falhas controladas, restore, isolamento e orçamento de recursos |

Cada etapa começa pelo caminho normal de uso e pelo menor conjunto de operações. Avançar ao próximo item somente após validação e checkpoint do anterior. Corrigir recuperação e segurança do caminho atual antes de adicionar conectores. [Durabilidade](durability.md) · [ADR de filas](../decisions/0003-execution-queue-comparison.md)
