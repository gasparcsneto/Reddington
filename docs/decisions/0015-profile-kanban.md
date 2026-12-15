# ADR 0015 · Quadros Kanban por perfil

**Estado** · Proposta validada em modelo SQLite na Continuidade 065.

Cada quadro pertence a um perfil e agrupa um grafo de cartões
com revisão compartilhada. Uma transação valida as duas pontas
da dependência, recusa ciclos e grava a alteração com o evento.
O cliente inicia o cartão somente após todos os pré-requisitos
chegarem a `done`. Cancelar um pré-requisito conserva a relação
para que o membro do perfil possa revisar a decisão.

Revisões por cartão permitiriam mais alterações concorrentes,
mas a validação de duas setas envolve cartões distintos. Uma
revisão do quadro estabelece a ordem de commit para todo o
grafo e permite ao cliente recarregar um snapshot coerente.
A abordagem pode gerar conflitos entre edições independentes.
Os limites do primeiro recorte delimitam as validações
enquanto o store e o editor são qualificados.

O quadro registra planejamento e decisões. Um futuro vínculo
ao motor de execução terá uma autorização verificável e sua
própria recuperação. O ID do cartão é local ao quadro e a
projeção da trilha evita conteúdo livre.
[Contrato e aceitação](../phase-1/profile-kanban-contract.md) ·
[ADR de objetivos por perfil](0014-profile-goals.md)

A Continuidade 066 materializa a decisão no SQLite v17. O
scope de identidade é compartilhado com os objetivos por
perfil. Cada leitura combinada usa um snapshot e retorna
páginas do histórico. As verificações do backup gerenciado
cobrem o grafo e sua trilha após a reabertura.
[Store e validação](../phase-1/profile-kanban-store.md)

A Continuidade 067 expõe o quadro por HTTP para membros
autenticados do perfil. O adaptador reutiliza as regras de
sessão da API de objetivos. O cliente envia a revisão esperada
e percorre o histórico por revisão usando o snapshot do store.
[API autenticada](../phase-1/profile-kanban-api.md)

A Continuidade 068 apresenta colunas e pré-requisitos no
Studio. Botões com navegação por teclado enviam os comandos
sobre a revisão exibida. Ao receber conflito, o cliente
recarrega o quadro e conserva a responsabilidade pela nova
decisão com o membro do perfil.
[Studio e validação](../phase-1/studio-profile-kanban.md)
