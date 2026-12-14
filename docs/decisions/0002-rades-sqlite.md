# ADR 0002 · SQLite local para o RADES inicial

**Estado.** Aceito para a infraestrutura de Fase 0.

O cliente Python com stdlib já está disponível e oferece transações SQLite e timeout para lock de escrita. O ledger mantém estado relacional e trilha em uma transação. Uma tabela de dependências mais um escritor de curta duração resolve a seleção inicial e o limite de uma tarefa ativa.

Arquivos JSON versionados são adequados para a definição do plano e um checkpoint público. Como store operacional, JSON exigiria travamento, recuperação de escrita parcial e validação de transições. PostgreSQL seria mais apropriado para múltiplas máquinas, com serviço e operação adicionais. Revisitar com evidências de disputa por escrita, necessidade multi-host ou custo real de coordenação. Banco e tokens ficam em diretório ignorado. [Política de continuidade](../rades/continuity-policy.md)
