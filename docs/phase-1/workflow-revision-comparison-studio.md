# Comparação de revisões no Studio

Em **Workflow draft**, o operador escolhe a revisão publicada para
comparar com a geração salva. O campo começa preenchido com a revisão
pública indicada no editor, quando existe. **More changes** mantém o
mesmo par de referências em cada página.

O Studio mostra os nomes dos campos alterados, os IDs de nós e as
contagens das conexões. O editor mantém a revisão usada em execuções,
a base do rascunho e a confirmação de publicação durante a consulta.
A API retorna os metadados da comparação em vez de enviar outro
documento de workflow ao editor.

Uma nova edição, um salvamento ou a abertura de outro workflow limpa
o resumo. Se a geração mudar em outra sessão, o Studio avisa o operador
para reabrir o rascunho. Respostas atrasadas são descartadas quando
já não correspondem à revisão, ao documento ou à sessão em tela.

O Chromium validou o par explícito, a paginação, a comparação com uma
revisão anterior, a invalidação por edição, o conflito de geração e
o escopo de operador em desktop e smartphone.

[Evidência](evidence/workflow-revision-comparison-studio.json) ·
[Checkpoint](../rades/workflow-revision-comparison-studio-state.json)
