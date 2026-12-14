# ADR 0004 · Fronteiras do runtime e contrato do editor

**Estado.** Aceito para o recorte local da Fase 1, condicionado à liberação registrada da fase.

SQLite é o store de autoridade inicial, com fila no mesmo banco. Documento versionado, envelopes de execução e eventos ordenados são tipos de domínio independentes de storage e transporte. Um adaptador distribuído preserva claim com fencing, commit atômico de checkpoint e evento e idempotência, mesmo quando usa outro banco ou entrega duplicada de mensagens.

O editor opera sobre o documento v1 e eventos da API. Um novo adaptador não muda a cardinalidade de portas, escopo de geração de IDs ou interpretação de parâmetros. Capabilities de execução e UI são publicadas separadamente. O primeiro executor local contém apenas operações puras. Os contratos de [núcleo](../phase-1/core-spec.md) e [durabilidade](../phase-1/durability.md) são a base para testes entre adaptadores.
