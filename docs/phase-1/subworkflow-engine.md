# Subworkflows puros no motor Rust

A API autenticada publica o IR v7 e admite manualmente a revisão
fixada. O passo `call` usa o ID e a revisão filha publicados,
encaminha o objeto confirmado do predecessor e devolve as folhas
ativas do filho. A publicação recusa alvo ausente, IR inelegível,
recursão, profundidade acima de quatro e árvores com mais de
dezesseis execuções.
[Contrato e formato](subworkflow-contract.md) ·
[Validação de grafo](../../src/model.rs)

O SQLite v26 registra reservas, participantes da árvore e
vínculos pai–filho. A admissão da raiz conta a árvore contra a
capacidade compartilhada de 128 vagas. As vias manual, por agenda
e por webhook consultam essa contagem. A filha usa uma vaga
reservada. Ao confirmar sua criação, o pai passa para
`awaiting_child` e libera o lease. O worker reavalia até 32
vínculos terminais por passagem e confirma o resultado no
checkpoint do pai. A retomada confere identidade, estado e época
e usa uma única transação.
[Store de subworkflows](../../src/workflow_call.rs) ·
[Fila comum](../../src/sqlite.rs)

O snapshot da execução expõe `parent_run` na filha e
`child_run` no passo de chamada. Os eventos de admissão,
retomada e falha registram `related_run`. A API local controla
cancelamento e replay pela raiz. A falha de uma filha propaga-se
pela cadeia de chamadas e encerra a árvore. O cancelamento fecha
os membros abertos. Uma saída acima de 64 KiB termina em
`invalid_output` antes de liberar os dependentes.
[Testes de estado e capacidade](../../tests/durable/workflow_call.rs)

No teste HTTP, a fixture bloqueou a confirmação do resultado
quando a filha já estava concluída. A reabertura preservou sua
identidade e liberou o pai sem nova admissão da filha. O replay
criou outra árvore com as publicações originais, mesmo após
atualizar pai e filho. A suíte Rust cobre migração v25,
concorrência, rollback, fencing, capacidade, cancelamento, falha
e tamanho do envelope.
[Teste HTTP](../../tests/workflow_call_smoke.py) ·
[Evidência](evidence/subworkflow-engine.json)

A edição IR v7 usa a API neste incremento. O próximo passo
integra a configuração e a inspeção da árvore no Studio. A
observação upstream de N8-011 mantém o recorte experimental
registrado na Continuidade 002.
