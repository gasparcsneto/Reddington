# Importação e exportação de workflows no Studio

O painel **Workflow import and export** fica no editor de
operador autenticado. A exportação baixa a revisão publicada
escolhida, com as dependências fixadas. O arquivo segue o formato
do servidor e mantém os bytes recebidos da API.
[API e contrato](workflow-portability-engine.md)

Para importar, o operador escolhe o arquivo JSON e o namespace.
A prévia apresenta o SHA-256, a raiz de destino e o mapeamento
entre publicações. Trocar o arquivo ou o namespace encerra a
revisão antiga. A confirmação usa o mesmo arquivo e o token
da prévia. O servidor resolve conflitos e confirma o recibo
após gravar o pacote.

O operador pode abrir o workflow importado depois de receber o
recibo. O painel preserva o documento que já estava aberto até essa
ação. A execução tem seu próprio botão. Contas de perfil usam a
área de perfil, com acesso apenas às suas funções autorizadas.

## Aceitação

O teste de navegador verifica teclado, foco, arquivo, SHA-256,
revisão anterior, conflito de namespace, revisão cancelada, recibo
idempotente e execução manual de uma publicação importada. Usa o
servidor Rust e SQLite temporário em uma rede isolada, com
viewports de desktop e smartphone.
[Evidência](evidence/studio-workflow-portability.json)
