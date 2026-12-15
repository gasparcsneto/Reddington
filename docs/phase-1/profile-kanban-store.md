# Store Kanban por perfil

A Continuidade 066 implementa o contrato Kanban na migração
SQLite v17. O store Rust acrescenta tabelas de quadros,
cartões, dependências e eventos. A migração mantém o
histórico de objetivos já gravado no esquema v16.
[Contrato](profile-kanban-contract.md) ·
[Migrações](../../src/sqlite.rs)

As operações recebem um escopo de perfil e conta derivado
da mesma sessão confiável. Objetivos e Kanban usam o mesmo
tipo de escopo. A etapa HTTP vai fornecer esse vínculo pela
identidade autenticada e verificar seu prazo durante a
transação. O store aceita uma verificação de autoridade
depois de obter o lock de escrita e antes do commit.

A criação atribui números de cartão locais ao quadro.
Chaves estrangeiras compostas vinculam as duas pontas das
dependências ao mesmo quadro. A busca recursiva usa
`UNION` para visitar cada vértice uma vez. A revisão
esperada do quadro protege estados e topologia em uma
transação imediata com o evento de auditoria. A prontidão
é derivada dos pré-requisitos e a transição de estado
continua manual.

A listagem de quadros usa chave como cursor. O histórico usa
revisão crescente. As páginas aceitam entre 1 e 50 itens.
Cartões, setas, estado do quadro e eventos da página são
lidos no mesmo snapshot. Os eventos apresentam metadados
fixos e IDs locais. A conta de auditoria fica no banco. Os
limites do contrato permanecem em 256 cartões, 1.024
dependências no quadro e 16 pré-requisitos por cartão.

O backup gerenciado conserva quadros, cartões, setas e o
histórico confirmado. O teste força falha de auditoria
e perda de autoridade antes do commit. Após reabrir o
arquivo, a revisão e o grafo correspondem ao último
commit. Depois de uma gravação válida, o arquivo de backup
restaura a mesma projeção. Os testes também cobrem corrida
entre setas opostas, isolamento, saturação e paginação.

O próximo incremento expõe o store pela API autenticada.
[Código](../../src/profile_kanban.rs) ·
[Testes](../../tests/durable/profile_kanban.rs) ·
[Evidência](evidence/profile-kanban-store.json) ·
[Checkpoint](../rades/profile-kanban-store-state.json)
