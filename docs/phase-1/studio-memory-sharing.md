# Concessões de memória no Studio

O painel **Shared memory** fica disponível a contas de perfil com filiação
configurada. O login retorna somente um indicador de elegibilidade. O
Studio mostra o perfil de origem e solicita chave da nota, conta e perfil
destinatários, permissão e prazo UTC.
[API autenticada](profile-memory-sharing-api.md) · [Editor](../../web/editor.js)

**Review grant** consulta metadados e a revisão no próprio perfil. A
confirmação mostra origem, revisão, destinatário, permissão e prazo. O
envio só ocorre em **Confirm sharing**. Editar um campo invalida a revisão
exibida. O servidor rejeita a revisão se a nota mudar entre a consulta e
a confirmação. Uma nova revisão inicia outro pedido. Se o mesmo pedido
for repetido após uma falha de comunicação, mantém sua chave de requisição.

Os catálogos **Received notes** e **Sent grants** usam os cursores da API.
O destinatário só abre o valor ao selecionar a chave recebida. O conteúdo
aparece como texto literal em um painel separado do editor privado. O dono
pode revisar e confirmar a revogação a partir das concessões enviadas.
Após a revogação, abrir a referência novamente usa a decisão vigente da
API. O Studio limpa o painel de leitura ao atualizar o catálogo, abrir
outra nota ou encerrar a sessão.

## Verificação

Com o binário de `cargo build --locked`, execute
`python3 tests/studio_memory_sharing_smoke.py` com Playwright e Chromium.
O ensaio usa a API real e contas sintéticas em 1440 × 900 e 390 × 844.
Confere foco de teclado, revisão obsoleta, prazo UTC, confirmação antes do
envio e da revogação, paginação, leitura literal e isolamento de uma segunda
conta no mesmo perfil. A CI roda as suítes Rust, Python e HTTP. O ensaio
de Chromium foi executado localmente.
[Ensaio](../../tests/studio_memory_sharing_smoke.py) ·
[Evidências](evidence/studio-memory-sharing.json) ·
[Checkpoint](../rades/studio-memory-sharing-state.json)
