# ADR 0025 · Pacote fechado de publicações de workflow

**Estado** · Validada no runtime local Rust, SQLite, HTTP e Studio.

O pacote v1 identifica um workflow raiz e reúne as publicações
exatas que ele referencia. Cada documento contém seus bytes
UTF-8 e seu SHA-256. O exportador ordena as referências e a
validação resolve toda a declaração dentro do pacote.

A prévia vincula o mapa de destino ao digest do envelope. Uma
publicação original fica associada a um ID novo em um namespace
explícito, com a revisão local 1. As chamadas preservam a
identidade de sua publicação alvo por remapeamento. O commit
revalida o mapa e os conflitos e grava o pacote e o recibo na
mesma transação. O digest e o namespace permitem reutilizar o
recibo em uma repetição idêntica.

O modelo cobre os IR puros atuais, limites de tamanho, tipos
numéricos, referências, autorização de operador, concorrência
e rollback. A API autentica o operador e exige a confirmação
da prévia vinculada aos bytes e ao namespace.
[API Rust](../phase-1/workflow-portability-engine.md) ·
[Contrato e testes](../phase-1/workflow-portability-contract.md)
[Aceitação visual](../phase-1/studio-workflow-portability.md)
