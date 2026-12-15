# Retenção de execuções no Studio

O painel **Run history retention** usa o workflow publicado
selecionado e fica disponível para operadores autenticados. A
política começa em **Keep run details**. Para ativá-la, o
operador escolhe **Expire run details**, salva uma duração
positiva e abre a prévia.
[Contrato da API](workflow-run-retention-api.md)

A revisão identifica o workflow, a data de corte UTC e as
execuções selecionadas. O operador pode percorrer as páginas,
fechar a revisão ou confirmar a página atual. O servidor
emite a prévia para a sessão por cinco minutos. Trocar o
workflow encerra a revisão na interface. Após a confirmação,
o Studio atualiza o histórico e marca os registros compactados
como **expired**. O botão desses registros fica desativado.

A interface aplica retenção mediante confirmação. A compactação
atua nos detalhes do store ativo. A administração do espaço
físico, do WAL e dos backups segue as políticas de armazenamento.

## Aceitação

Chromium executa o fluxo com teclado em desktop e smartphone.
O teste usa o runtime Rust e SQLite temporário. Ele cobre
política desativada, duração, paginação, vínculo da revisão ao
workflow, cancelamento, expiração da prévia, confirmação e
atualização de histórico. O perfil tem acesso apenas à área
autorizada, e a execução protegida continua disponível.
[Evidência](evidence/studio-workflow-run-retention.json)
