# Store Rust para retenção de detalhes de execução

O SQLite v28 acrescenta a política por workflow, a marca de
expiração e o recibo confirmado. A migração conserva registros
anteriores e deixa a retenção desativada. O prazo precisa de
configuração explícita por um operador. O store recebe a revisão
esperada da política para evitar sobrescrever outra sessão.
[Contrato](workflow-run-retention-contract.md) ·
[ADR 0026](../decisions/0026-workflow-run-retention.md)

A prévia faz uma leitura consistente. Ela examina até 128
registros e seleciona até 16 candidatos. O cursor conserva o
corte avaliado. A aplicação verifica o digest, a política, o
relógio e cada vínculo em uma transação de escrita. O recibo
contém IDs compactados, o horário de aplicação e a identidade
validada do operador. Repetir a mesma confirmação reusa o
recibo gravado.

Runs compactados mantêm os IDs, revisões e estados. Seus
detalhes, eventos e replay retornam `410 Gone` nas rotas
existentes. Um evento sanitizado mantém o maior cursor e um
resumo de histórico apresenta a data de expiração. O store
verifica a marca de expiração dentro da transação que admite
replay ou vincula efeitos. Runs com vínculo de trigger,
idempotência, replay, subworkflow, MCP ou efeito conservam seus
detalhes.

O teste usa dados locais e passa pela fila, pelo worker e pelas
rotinas de backup. O teste de migração reabre o esquema v27;
os testes concorrentes fazem duas confirmações e disputam
replay com retenção. As operações de política, prévia e
confirmação serão expostas em um incremento separado.
[Evidência](evidence/workflow-run-retention-store.json)
