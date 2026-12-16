# Restauração de revisão no armazenamento

A migração 34 acrescenta os recibos de restauração. O store Rust
copia uma revisão publicada do workflow para uma nova geração
de rascunho, após confirmar a publicação ativa esperada e a
geração de partida. O próprio caminho de gravação de rascunhos
aplica o limite de tamanho e a precondição de geração.

A cópia e o recibo entram na mesma transação SQLite. O mesmo
operador recupera o recibo ao repetir a chave com os seletores
originais, inclusive depois de reiniciar o processo e avançar
a publicação ou o rascunho. A chave com outro operador ou
seletores retorna conflito. A transação identifica uma origem
ou publicação ativa protegida por MCP e aplica a política
existente antes de gravar o rascunho.

Sete testes Rust verificam a cópia histórica com runs ativos
preservados, recuperação de recibo, autorização, precondições,
política MCP, concorrência, rollback e migração da versão 33.
O store retorna apenas geração, origem e base no recibo.
A próxima tarefa expõe a confirmação pela API de operador.

[Evidência](evidence/workflow-revision-restore-store.json) ·
[Checkpoint](../rades/workflow-revision-restore-store-state.json)
