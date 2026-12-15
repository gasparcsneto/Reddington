# F1-STUDIO-MCP-WORKFLOW · Revisão de nó MCP no Studio

Um operador autenticado pode adicionar um nó MCP preview ao workflow
quando o supervisor anuncia a fixture disponível. O editor configura
o predecessor, o texto literal e o limite de caracteres. A presença
do nó produz um documento v2 e a publicação conserva o hash do pacote
fixado. Editar o documento cria outra revisão.

O painel de execução abre quando o predecessor confirma o checkpoint.
**Review pinned step** carrega a proposta e os argumentos da revisão
do run. **Approve workflow step** emite um recibo para a geração revisada.
**Dispatch approved step** consome esse recibo no supervisor. A página
exibe a saída, a geração, o operador e os eventos da reserva. Um recibo
substituído ou vencido exige nova revisão. O replay abre uma proposta
própria para a revisão original. Perfis e instalações sem capacidade
MCP ficam sem os controles de despacho.
[Requisitos de configuração e API](mcp-workflow-dispatch.md)

## Validação visual

Chromium em 1440 × 900 e 390 × 844 executou o fluxo autenticado com
Bubblewrap ativo. O teste usou Enter e Tab nas ações, conferiu foco
e largura da página, editou uma segunda revisão com o primeiro run
em espera e verificou que os argumentos exibidos permaneciam fixados.
Também verificou a recusa de recibo obsoleto e a nova aprovação no
replay. Os ensaios do editor v1 e do preview avulso passaram.
[Ensaio reproduzível](../../tests/studio_mcp_workflow_smoke.py)

## Cancelamento com isolamento real

O ensaio compila um binário de teste em diretório temporário, com
uma variante fixada da fixture que demora quatro segundos em uma
chamada específica. O peer sinaliza a entrada na chamada lenta
mudando o nome de seu próprio processo. O teste observa o peer
num namespace PID distinto, registra PID e instantes de criação da
árvore de processos, e começa a medir ao enviar o cancelamento HTTP.
O limite é 1,5 segundo para todos os processos observados deixarem
de executar e para o pedido de despacho devolver a vaga. Enquanto a
chamada lenta ocupa a vaga, um segundo despacho recebe HTTP 429.
Após o cancelamento, esse despacho conclui e o run cancelado continua
sem saída MCP mesmo depois do prazo original da fixture. O teste
considera um processo zumbi encerrado para fins de execução.
A amostra no Cloud mediu 12,6 ms entre o envio do cancelamento e
o encerramento dos quatro processos observados.
A CI registra a medição quando o sandbox está disponível, ou a recusa
de despacho quando a capacidade está indisponível.
[Ensaio de cancelamento](../../tests/mcp_workflow_cancel_smoke.py) ·
[Orientação de supervisão](https://github.com/gasparcsneto/Reddington/pull/12#issuecomment-7722312893)

Para reproduzir, compile o binário com `cargo build --locked`, instale
Chromium e Playwright no ambiente de teste e execute
`python3 tests/studio_mcp_workflow_smoke.py --require-sandbox`.
Para a medição execute
`python3 tests/mcp_workflow_cancel_smoke.py --require-sandbox`.
O consumo de tokens ficou indisponível para este lote.

## Retomada

`F1-SKILLS-CONTRACT` especifica publicação e revisão local de skills
versionadas, seu vínculo com perfis, proveniência e limites de confiança.
A aceitação inclui testes do contrato para acesso cruzado, revisão
imutável e conteúdo que tenta ampliar as permissões do perfil.
