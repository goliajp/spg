// CODEGEN: PostgreSQL 18.6's pg_type rows for its built-in types (pg_catalog, oid < 16384)
//! The built-in types as PostgreSQL 18.6 lists them, one row a line:
//! `oid|typname|typlen|typbyval|typtype|typcategory|typispreferred|typdelim|
//! typrelid|typsubscript (oid|name)|typelem|typarray|typinput, typoutput,
//! typreceive, typsend, typmodin, typmodout, typanalyze (oid|name each)|
//! typalign|typstorage|typtypmod|typndims|typcollation`.

use alloc::string::String;
use alloc::vec::Vec;

use spg_storage::{Row, Value};

const TYPES: &str = r#"16|bool|1|t|b|B|t|,|0|0|-|0|1000|1242|boolin|1243|boolout|2436|boolrecv|2437|boolsend|0|-|0|-|0|-|c|p|-1|0|0
17|bytea|-1|f|b|U|f|,|0|0|-|0|1001|1244|byteain|31|byteaout|2412|bytearecv|2413|byteasend|0|-|0|-|0|-|i|x|-1|0|0
18|char|1|t|b|Z|f|,|0|0|-|0|1002|1245|charin|33|charout|2434|charrecv|2435|charsend|0|-|0|-|0|-|c|p|-1|0|0
19|name|64|f|b|S|f|,|0|6180|raw_array_subscript_handler|18|1003|34|namein|35|nameout|2422|namerecv|2423|namesend|0|-|0|-|0|-|c|p|-1|0|950
20|int8|8|t|b|N|f|,|0|0|-|0|1016|460|int8in|461|int8out|2408|int8recv|2409|int8send|0|-|0|-|0|-|d|p|-1|0|0
21|int2|2|t|b|N|f|,|0|0|-|0|1005|38|int2in|39|int2out|2404|int2recv|2405|int2send|0|-|0|-|0|-|s|p|-1|0|0
22|int2vector|-1|f|b|A|f|,|0|6179|array_subscript_handler|21|1006|40|int2vectorin|41|int2vectorout|2410|int2vectorrecv|2411|int2vectorsend|0|-|0|-|0|-|i|p|-1|0|0
23|int4|4|t|b|N|f|,|0|0|-|0|1007|42|int4in|43|int4out|2406|int4recv|2407|int4send|0|-|0|-|0|-|i|p|-1|0|0
24|regproc|4|t|b|N|f|,|0|0|-|0|1008|44|regprocin|45|regprocout|2444|regprocrecv|2445|regprocsend|0|-|0|-|0|-|i|p|-1|0|0
25|text|-1|f|b|S|t|,|0|0|-|0|1009|46|textin|47|textout|2414|textrecv|2415|textsend|0|-|0|-|0|-|i|x|-1|0|100
26|oid|4|t|b|N|t|,|0|0|-|0|1028|1798|oidin|1799|oidout|2418|oidrecv|2419|oidsend|0|-|0|-|0|-|i|p|-1|0|0
27|tid|6|f|b|U|f|,|0|0|-|0|1010|48|tidin|49|tidout|2438|tidrecv|2439|tidsend|0|-|0|-|0|-|s|p|-1|0|0
28|xid|4|t|b|U|f|,|0|0|-|0|1011|50|xidin|51|xidout|2440|xidrecv|2441|xidsend|0|-|0|-|0|-|i|p|-1|0|0
29|cid|4|t|b|U|f|,|0|0|-|0|1012|52|cidin|53|cidout|2442|cidrecv|2443|cidsend|0|-|0|-|0|-|i|p|-1|0|0
30|oidvector|-1|f|b|A|f|,|0|6179|array_subscript_handler|26|1013|54|oidvectorin|55|oidvectorout|2420|oidvectorrecv|2421|oidvectorsend|0|-|0|-|0|-|i|p|-1|0|0
32|pg_ddl_command|8|t|p|P|f|,|0|0|-|0|0|86|pg_ddl_command_in|87|pg_ddl_command_out|88|pg_ddl_command_recv|90|pg_ddl_command_send|0|-|0|-|0|-|d|p|-1|0|0
71|pg_type|-1|f|c|C|f|,|1247|0|-|0|210|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
75|pg_attribute|-1|f|c|C|f|,|1249|0|-|0|270|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
81|pg_proc|-1|f|c|C|f|,|1255|0|-|0|272|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
83|pg_class|-1|f|c|C|f|,|1259|0|-|0|273|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
114|json|-1|f|b|U|f|,|0|0|-|0|199|321|json_in|322|json_out|323|json_recv|324|json_send|0|-|0|-|0|-|i|x|-1|0|0
142|xml|-1|f|b|U|f|,|0|0|-|0|143|2893|xml_in|2894|xml_out|2898|xml_recv|2899|xml_send|0|-|0|-|0|-|i|x|-1|0|0
143|_xml|-1|f|b|A|f|,|0|6179|array_subscript_handler|142|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
194|pg_node_tree|-1|f|b|Z|f|,|0|0|-|0|0|195|pg_node_tree_in|196|pg_node_tree_out|197|pg_node_tree_recv|198|pg_node_tree_send|0|-|0|-|0|-|i|x|-1|0|100
199|_json|-1|f|b|A|f|,|0|6179|array_subscript_handler|114|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
210|_pg_type|-1|f|b|A|f|,|0|6179|array_subscript_handler|71|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
269|table_am_handler|4|t|p|P|f|,|0|0|-|0|0|267|table_am_handler_in|268|table_am_handler_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
270|_pg_attribute|-1|f|b|A|f|,|0|6179|array_subscript_handler|75|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
271|_xid8|-1|f|b|A|f|,|0|6179|array_subscript_handler|5069|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
272|_pg_proc|-1|f|b|A|f|,|0|6179|array_subscript_handler|81|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
273|_pg_class|-1|f|b|A|f|,|0|6179|array_subscript_handler|83|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
325|index_am_handler|4|t|p|P|f|,|0|0|-|0|0|326|index_am_handler_in|327|index_am_handler_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
600|point|16|f|b|G|f|,|0|6180|raw_array_subscript_handler|701|1017|117|point_in|118|point_out|2428|point_recv|2429|point_send|0|-|0|-|0|-|d|p|-1|0|0
601|lseg|32|f|b|G|f|,|0|6180|raw_array_subscript_handler|600|1018|119|lseg_in|120|lseg_out|2480|lseg_recv|2481|lseg_send|0|-|0|-|0|-|d|p|-1|0|0
602|path|-1|f|b|G|f|,|0|0|-|0|1019|121|path_in|122|path_out|2482|path_recv|2483|path_send|0|-|0|-|0|-|d|x|-1|0|0
603|box|32|f|b|G|f|;|0|6180|raw_array_subscript_handler|600|1020|123|box_in|124|box_out|2484|box_recv|2485|box_send|0|-|0|-|0|-|d|p|-1|0|0
604|polygon|-1|f|b|G|f|,|0|0|-|0|1027|347|poly_in|348|poly_out|2486|poly_recv|2487|poly_send|0|-|0|-|0|-|d|x|-1|0|0
628|line|24|f|b|G|f|,|0|6180|raw_array_subscript_handler|701|629|1490|line_in|1491|line_out|2488|line_recv|2489|line_send|0|-|0|-|0|-|d|p|-1|0|0
629|_line|-1|f|b|A|f|,|0|6179|array_subscript_handler|628|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
650|cidr|-1|f|b|I|f|,|0|0|-|0|651|1267|cidr_in|1427|cidr_out|2498|cidr_recv|2499|cidr_send|0|-|0|-|0|-|i|m|-1|0|0
651|_cidr|-1|f|b|A|f|,|0|6179|array_subscript_handler|650|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
700|float4|4|t|b|N|f|,|0|0|-|0|1021|200|float4in|201|float4out|2424|float4recv|2425|float4send|0|-|0|-|0|-|i|p|-1|0|0
701|float8|8|t|b|N|t|,|0|0|-|0|1022|214|float8in|215|float8out|2426|float8recv|2427|float8send|0|-|0|-|0|-|d|p|-1|0|0
705|unknown|-2|f|p|X|f|,|0|0|-|0|0|109|unknownin|110|unknownout|2416|unknownrecv|2417|unknownsend|0|-|0|-|0|-|c|p|-1|0|0
718|circle|24|f|b|G|f|,|0|0|-|0|719|1450|circle_in|1451|circle_out|2490|circle_recv|2491|circle_send|0|-|0|-|0|-|d|p|-1|0|0
719|_circle|-1|f|b|A|f|,|0|6179|array_subscript_handler|718|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
774|macaddr8|8|f|b|U|f|,|0|0|-|0|775|4110|macaddr8_in|4111|macaddr8_out|3446|macaddr8_recv|3447|macaddr8_send|0|-|0|-|0|-|i|p|-1|0|0
775|_macaddr8|-1|f|b|A|f|,|0|6179|array_subscript_handler|774|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
790|money|8|t|b|N|f|,|0|0|-|0|791|886|cash_in|887|cash_out|2492|cash_recv|2493|cash_send|0|-|0|-|0|-|d|p|-1|0|0
791|_money|-1|f|b|A|f|,|0|6179|array_subscript_handler|790|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
829|macaddr|6|f|b|U|f|,|0|0|-|0|1040|436|macaddr_in|437|macaddr_out|2494|macaddr_recv|2495|macaddr_send|0|-|0|-|0|-|i|p|-1|0|0
869|inet|-1|f|b|I|t|,|0|0|-|0|1041|910|inet_in|911|inet_out|2496|inet_recv|2497|inet_send|0|-|0|-|0|-|i|m|-1|0|0
1000|_bool|-1|f|b|A|f|,|0|6179|array_subscript_handler|16|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1001|_bytea|-1|f|b|A|f|,|0|6179|array_subscript_handler|17|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1002|_char|-1|f|b|A|f|,|0|6179|array_subscript_handler|18|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1003|_name|-1|f|b|A|f|,|0|6179|array_subscript_handler|19|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|950
1005|_int2|-1|f|b|A|f|,|0|6179|array_subscript_handler|21|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1006|_int2vector|-1|f|b|A|f|,|0|6179|array_subscript_handler|22|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1007|_int4|-1|f|b|A|f|,|0|6179|array_subscript_handler|23|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1008|_regproc|-1|f|b|A|f|,|0|6179|array_subscript_handler|24|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1009|_text|-1|f|b|A|f|,|0|6179|array_subscript_handler|25|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|100
1010|_tid|-1|f|b|A|f|,|0|6179|array_subscript_handler|27|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1011|_xid|-1|f|b|A|f|,|0|6179|array_subscript_handler|28|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1012|_cid|-1|f|b|A|f|,|0|6179|array_subscript_handler|29|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1013|_oidvector|-1|f|b|A|f|,|0|6179|array_subscript_handler|30|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1014|_bpchar|-1|f|b|A|f|,|0|6179|array_subscript_handler|1042|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2913|bpchartypmodin|2914|bpchartypmodout|3816|array_typanalyze|i|x|-1|0|100
1015|_varchar|-1|f|b|A|f|,|0|6179|array_subscript_handler|1043|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2915|varchartypmodin|2916|varchartypmodout|3816|array_typanalyze|i|x|-1|0|100
1016|_int8|-1|f|b|A|f|,|0|6179|array_subscript_handler|20|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1017|_point|-1|f|b|A|f|,|0|6179|array_subscript_handler|600|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1018|_lseg|-1|f|b|A|f|,|0|6179|array_subscript_handler|601|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1019|_path|-1|f|b|A|f|,|0|6179|array_subscript_handler|602|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1020|_box|-1|f|b|A|f|;|0|6179|array_subscript_handler|603|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1021|_float4|-1|f|b|A|f|,|0|6179|array_subscript_handler|700|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1022|_float8|-1|f|b|A|f|,|0|6179|array_subscript_handler|701|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1027|_polygon|-1|f|b|A|f|,|0|6179|array_subscript_handler|604|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1028|_oid|-1|f|b|A|f|,|0|6179|array_subscript_handler|26|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1033|aclitem|16|f|b|U|f|,|0|0|-|0|1034|1031|aclitemin|1032|aclitemout|0|-|0|-|0|-|0|-|0|-|d|p|-1|0|0
1034|_aclitem|-1|f|b|A|f|,|0|6179|array_subscript_handler|1033|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
1040|_macaddr|-1|f|b|A|f|,|0|6179|array_subscript_handler|829|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1041|_inet|-1|f|b|A|f|,|0|6179|array_subscript_handler|869|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1042|bpchar|-1|f|b|S|f|,|0|0|-|0|1014|1044|bpcharin|1045|bpcharout|2430|bpcharrecv|2431|bpcharsend|2913|bpchartypmodin|2914|bpchartypmodout|0|-|i|x|-1|0|100
1043|varchar|-1|f|b|S|f|,|0|0|-|0|1015|1046|varcharin|1047|varcharout|2432|varcharrecv|2433|varcharsend|2915|varchartypmodin|2916|varchartypmodout|0|-|i|x|-1|0|100
1082|date|4|t|b|D|f|,|0|0|-|0|1182|1084|date_in|1085|date_out|2468|date_recv|2469|date_send|0|-|0|-|0|-|i|p|-1|0|0
1083|time|8|t|b|D|f|,|0|0|-|0|1183|1143|time_in|1144|time_out|2470|time_recv|2471|time_send|2909|timetypmodin|2910|timetypmodout|0|-|d|p|-1|0|0
1114|timestamp|8|t|b|D|f|,|0|0|-|0|1115|1312|timestamp_in|1313|timestamp_out|2474|timestamp_recv|2475|timestamp_send|2905|timestamptypmodin|2906|timestamptypmodout|0|-|d|p|-1|0|0
1115|_timestamp|-1|f|b|A|f|,|0|6179|array_subscript_handler|1114|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2905|timestamptypmodin|2906|timestamptypmodout|3816|array_typanalyze|d|x|-1|0|0
1182|_date|-1|f|b|A|f|,|0|6179|array_subscript_handler|1082|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1183|_time|-1|f|b|A|f|,|0|6179|array_subscript_handler|1083|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2909|timetypmodin|2910|timetypmodout|3816|array_typanalyze|d|x|-1|0|0
1184|timestamptz|8|t|b|D|t|,|0|0|-|0|1185|1150|timestamptz_in|1151|timestamptz_out|2476|timestamptz_recv|2477|timestamptz_send|2907|timestamptztypmodin|2908|timestamptztypmodout|0|-|d|p|-1|0|0
1185|_timestamptz|-1|f|b|A|f|,|0|6179|array_subscript_handler|1184|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2907|timestamptztypmodin|2908|timestamptztypmodout|3816|array_typanalyze|d|x|-1|0|0
1186|interval|16|f|b|T|t|,|0|0|-|0|1187|1160|interval_in|1161|interval_out|2478|interval_recv|2479|interval_send|2903|intervaltypmodin|2904|intervaltypmodout|0|-|d|p|-1|0|0
1187|_interval|-1|f|b|A|f|,|0|6179|array_subscript_handler|1186|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2903|intervaltypmodin|2904|intervaltypmodout|3816|array_typanalyze|d|x|-1|0|0
1231|_numeric|-1|f|b|A|f|,|0|6179|array_subscript_handler|1700|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2917|numerictypmodin|2918|numerictypmodout|3816|array_typanalyze|i|x|-1|0|0
1248|pg_database|-1|f|c|C|f|,|1262|0|-|0|10052|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
1263|_cstring|-1|f|b|A|f|,|0|6179|array_subscript_handler|2275|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
1266|timetz|12|f|b|D|f|,|0|0|-|0|1270|1350|timetz_in|1351|timetz_out|2472|timetz_recv|2473|timetz_send|2911|timetztypmodin|2912|timetztypmodout|0|-|d|p|-1|0|0
1270|_timetz|-1|f|b|A|f|,|0|6179|array_subscript_handler|1266|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2911|timetztypmodin|2912|timetztypmodout|3816|array_typanalyze|d|x|-1|0|0
1560|bit|-1|f|b|V|f|,|0|0|-|0|1561|1564|bit_in|1565|bit_out|2456|bit_recv|2457|bit_send|2919|bittypmodin|2920|bittypmodout|0|-|i|x|-1|0|0
1561|_bit|-1|f|b|A|f|,|0|6179|array_subscript_handler|1560|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2919|bittypmodin|2920|bittypmodout|3816|array_typanalyze|i|x|-1|0|0
1562|varbit|-1|f|b|V|t|,|0|0|-|0|1563|1579|varbit_in|1580|varbit_out|2458|varbit_recv|2459|varbit_send|2902|varbittypmodin|2921|varbittypmodout|0|-|i|x|-1|0|0
1563|_varbit|-1|f|b|A|f|,|0|6179|array_subscript_handler|1562|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|2902|varbittypmodin|2921|varbittypmodout|3816|array_typanalyze|i|x|-1|0|0
1700|numeric|-1|f|b|N|f|,|0|0|-|0|1231|1701|numeric_in|1702|numeric_out|2460|numeric_recv|2461|numeric_send|2917|numerictypmodin|2918|numerictypmodout|0|-|i|m|-1|0|0
1790|refcursor|-1|f|b|U|f|,|0|0|-|0|2201|46|textin|47|textout|2414|textrecv|2415|textsend|0|-|0|-|0|-|i|x|-1|0|0
2201|_refcursor|-1|f|b|A|f|,|0|6179|array_subscript_handler|1790|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2202|regprocedure|4|t|b|N|f|,|0|0|-|0|2207|2212|regprocedurein|2213|regprocedureout|2446|regprocedurerecv|2447|regproceduresend|0|-|0|-|0|-|i|p|-1|0|0
2203|regoper|4|t|b|N|f|,|0|0|-|0|2208|2214|regoperin|2215|regoperout|2448|regoperrecv|2449|regopersend|0|-|0|-|0|-|i|p|-1|0|0
2204|regoperator|4|t|b|N|f|,|0|0|-|0|2209|2216|regoperatorin|2217|regoperatorout|2450|regoperatorrecv|2451|regoperatorsend|0|-|0|-|0|-|i|p|-1|0|0
2205|regclass|4|t|b|N|f|,|0|0|-|0|2210|2218|regclassin|2219|regclassout|2452|regclassrecv|2453|regclasssend|0|-|0|-|0|-|i|p|-1|0|0
2206|regtype|4|t|b|N|f|,|0|0|-|0|2211|2220|regtypein|2221|regtypeout|2454|regtyperecv|2455|regtypesend|0|-|0|-|0|-|i|p|-1|0|0
2207|_regprocedure|-1|f|b|A|f|,|0|6179|array_subscript_handler|2202|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2208|_regoper|-1|f|b|A|f|,|0|6179|array_subscript_handler|2203|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2209|_regoperator|-1|f|b|A|f|,|0|6179|array_subscript_handler|2204|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2210|_regclass|-1|f|b|A|f|,|0|6179|array_subscript_handler|2205|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2211|_regtype|-1|f|b|A|f|,|0|6179|array_subscript_handler|2206|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2249|record|-1|f|p|P|f|,|0|0|-|0|2287|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
2275|cstring|-2|f|p|P|f|,|0|0|-|0|1263|2292|cstring_in|2293|cstring_out|2500|cstring_recv|2501|cstring_send|0|-|0|-|0|-|c|p|-1|0|0
2276|any|4|t|p|P|f|,|0|0|-|0|0|2294|any_in|2295|any_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
2277|anyarray|-1|f|p|P|f|,|0|0|-|0|0|2296|anyarray_in|2297|anyarray_out|2502|anyarray_recv|2503|anyarray_send|0|-|0|-|0|-|d|x|-1|0|0
2278|void|4|t|p|P|f|,|0|0|-|0|0|2298|void_in|2299|void_out|3120|void_recv|3121|void_send|0|-|0|-|0|-|i|p|-1|0|0
2279|trigger|4|t|p|P|f|,|0|0|-|0|0|2300|trigger_in|2301|trigger_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
2280|language_handler|4|t|p|P|f|,|0|0|-|0|0|2302|language_handler_in|2303|language_handler_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
2281|internal|8|t|p|P|f|,|0|0|-|0|0|2304|internal_in|2305|internal_out|0|-|0|-|0|-|0|-|0|-|d|p|-1|0|0
2283|anyelement|4|t|p|P|f|,|0|0|-|0|0|2312|anyelement_in|2313|anyelement_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
2287|_record|-1|f|p|P|f|,|0|6179|array_subscript_handler|2249|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
2776|anynonarray|4|t|p|P|f|,|0|0|-|0|0|2777|anynonarray_in|2778|anynonarray_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
2842|pg_authid|-1|f|c|C|f|,|1260|0|-|0|10057|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
2843|pg_auth_members|-1|f|c|C|f|,|1261|0|-|0|10058|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
2949|_txid_snapshot|-1|f|b|A|f|,|0|6179|array_subscript_handler|2970|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
2950|uuid|16|f|b|U|f|,|0|0|-|0|2951|2952|uuid_in|2953|uuid_out|2961|uuid_recv|2962|uuid_send|0|-|0|-|0|-|c|p|-1|0|0
2951|_uuid|-1|f|b|A|f|,|0|6179|array_subscript_handler|2950|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
2970|txid_snapshot|-1|f|b|U|f|,|0|0|-|0|2949|2939|txid_snapshot_in|2940|txid_snapshot_out|2941|txid_snapshot_recv|2942|txid_snapshot_send|0|-|0|-|0|-|d|x|-1|0|0
3115|fdw_handler|4|t|p|P|f|,|0|0|-|0|0|3116|fdw_handler_in|3117|fdw_handler_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
3220|pg_lsn|8|t|b|U|f|,|0|0|-|0|3221|3229|pg_lsn_in|3230|pg_lsn_out|3238|pg_lsn_recv|3239|pg_lsn_send|0|-|0|-|0|-|d|p|-1|0|0
3221|_pg_lsn|-1|f|b|A|f|,|0|6179|array_subscript_handler|3220|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
3310|tsm_handler|4|t|p|P|f|,|0|0|-|0|0|3311|tsm_handler_in|3312|tsm_handler_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
3361|pg_ndistinct|-1|f|b|Z|f|,|0|0|-|0|0|3355|pg_ndistinct_in|3356|pg_ndistinct_out|3357|pg_ndistinct_recv|3358|pg_ndistinct_send|0|-|0|-|0|-|i|x|-1|0|100
3402|pg_dependencies|-1|f|b|Z|f|,|0|0|-|0|0|3404|pg_dependencies_in|3405|pg_dependencies_out|3406|pg_dependencies_recv|3407|pg_dependencies_send|0|-|0|-|0|-|i|x|-1|0|100
3500|anyenum|4|t|p|P|f|,|0|0|-|0|0|3504|anyenum_in|3505|anyenum_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
3614|tsvector|-1|f|b|U|f|,|0|0|-|0|3643|3610|tsvectorin|3611|tsvectorout|3639|tsvectorrecv|3638|tsvectorsend|0|-|0|-|3688|ts_typanalyze|i|x|-1|0|0
3615|tsquery|-1|f|b|U|f|,|0|0|-|0|3645|3612|tsqueryin|3613|tsqueryout|3641|tsqueryrecv|3640|tsquerysend|0|-|0|-|0|-|i|p|-1|0|0
3642|gtsvector|-1|f|b|U|f|,|0|0|-|0|3644|3646|gtsvectorin|3647|gtsvectorout|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
3643|_tsvector|-1|f|b|A|f|,|0|6179|array_subscript_handler|3614|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3644|_gtsvector|-1|f|b|A|f|,|0|6179|array_subscript_handler|3642|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3645|_tsquery|-1|f|b|A|f|,|0|6179|array_subscript_handler|3615|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3734|regconfig|4|t|b|N|f|,|0|0|-|0|3735|3736|regconfigin|3737|regconfigout|3738|regconfigrecv|3739|regconfigsend|0|-|0|-|0|-|i|p|-1|0|0
3735|_regconfig|-1|f|b|A|f|,|0|6179|array_subscript_handler|3734|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3769|regdictionary|4|t|b|N|f|,|0|0|-|0|3770|3771|regdictionaryin|3772|regdictionaryout|3773|regdictionaryrecv|3774|regdictionarysend|0|-|0|-|0|-|i|p|-1|0|0
3770|_regdictionary|-1|f|b|A|f|,|0|6179|array_subscript_handler|3769|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3802|jsonb|-1|f|b|U|f|,|0|6098|jsonb_subscript_handler|0|3807|3806|jsonb_in|3804|jsonb_out|3805|jsonb_recv|3803|jsonb_send|0|-|0|-|0|-|i|x|-1|0|0
3807|_jsonb|-1|f|b|A|f|,|0|6179|array_subscript_handler|3802|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3831|anyrange|-1|f|p|P|f|,|0|0|-|0|0|3832|anyrange_in|3833|anyrange_out|0|-|0|-|0|-|0|-|0|-|d|x|-1|0|0
3838|event_trigger|4|t|p|P|f|,|0|0|-|0|0|3594|event_trigger_in|3595|event_trigger_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
3904|int4range|-1|f|r|R|f|,|0|0|-|0|3905|3834|range_in|3835|range_out|3836|range_recv|3837|range_send|0|-|0|-|3916|range_typanalyze|i|x|-1|0|0
3905|_int4range|-1|f|b|A|f|,|0|6179|array_subscript_handler|3904|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3906|numrange|-1|f|r|R|f|,|0|0|-|0|3907|3834|range_in|3835|range_out|3836|range_recv|3837|range_send|0|-|0|-|3916|range_typanalyze|i|x|-1|0|0
3907|_numrange|-1|f|b|A|f|,|0|6179|array_subscript_handler|3906|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3908|tsrange|-1|f|r|R|f|,|0|0|-|0|3909|3834|range_in|3835|range_out|3836|range_recv|3837|range_send|0|-|0|-|3916|range_typanalyze|d|x|-1|0|0
3909|_tsrange|-1|f|b|A|f|,|0|6179|array_subscript_handler|3908|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
3910|tstzrange|-1|f|r|R|f|,|0|0|-|0|3911|3834|range_in|3835|range_out|3836|range_recv|3837|range_send|0|-|0|-|3916|range_typanalyze|d|x|-1|0|0
3911|_tstzrange|-1|f|b|A|f|,|0|6179|array_subscript_handler|3910|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
3912|daterange|-1|f|r|R|f|,|0|0|-|0|3913|3834|range_in|3835|range_out|3836|range_recv|3837|range_send|0|-|0|-|3916|range_typanalyze|i|x|-1|0|0
3913|_daterange|-1|f|b|A|f|,|0|6179|array_subscript_handler|3912|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
3926|int8range|-1|f|r|R|f|,|0|0|-|0|3927|3834|range_in|3835|range_out|3836|range_recv|3837|range_send|0|-|0|-|3916|range_typanalyze|d|x|-1|0|0
3927|_int8range|-1|f|b|A|f|,|0|6179|array_subscript_handler|3926|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
4066|pg_shseclabel|-1|f|c|C|f|,|3592|0|-|0|10093|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
4072|jsonpath|-1|f|b|U|f|,|0|0|-|0|4073|4001|jsonpath_in|4003|jsonpath_out|4002|jsonpath_recv|4004|jsonpath_send|0|-|0|-|0|-|i|x|-1|0|0
4073|_jsonpath|-1|f|b|A|f|,|0|6179|array_subscript_handler|4072|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
4089|regnamespace|4|t|b|N|f|,|0|0|-|0|4090|4084|regnamespacein|4085|regnamespaceout|4087|regnamespacerecv|4088|regnamespacesend|0|-|0|-|0|-|i|p|-1|0|0
4090|_regnamespace|-1|f|b|A|f|,|0|6179|array_subscript_handler|4089|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
4096|regrole|4|t|b|N|f|,|0|0|-|0|4097|4098|regrolein|4092|regroleout|4094|regrolerecv|4095|regrolesend|0|-|0|-|0|-|i|p|-1|0|0
4097|_regrole|-1|f|b|A|f|,|0|6179|array_subscript_handler|4096|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
4191|regcollation|4|t|b|N|f|,|0|0|-|0|4192|4193|regcollationin|4194|regcollationout|4196|regcollationrecv|4197|regcollationsend|0|-|0|-|0|-|i|p|-1|0|0
4192|_regcollation|-1|f|b|A|f|,|0|6179|array_subscript_handler|4191|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
4451|int4multirange|-1|f|m|R|f|,|0|0|-|0|6150|4231|multirange_in|4232|multirange_out|4233|multirange_recv|4234|multirange_send|0|-|0|-|4242|multirange_typanalyze|i|x|-1|0|0
4532|nummultirange|-1|f|m|R|f|,|0|0|-|0|6151|4231|multirange_in|4232|multirange_out|4233|multirange_recv|4234|multirange_send|0|-|0|-|4242|multirange_typanalyze|i|x|-1|0|0
4533|tsmultirange|-1|f|m|R|f|,|0|0|-|0|6152|4231|multirange_in|4232|multirange_out|4233|multirange_recv|4234|multirange_send|0|-|0|-|4242|multirange_typanalyze|d|x|-1|0|0
4534|tstzmultirange|-1|f|m|R|f|,|0|0|-|0|6153|4231|multirange_in|4232|multirange_out|4233|multirange_recv|4234|multirange_send|0|-|0|-|4242|multirange_typanalyze|d|x|-1|0|0
4535|datemultirange|-1|f|m|R|f|,|0|0|-|0|6155|4231|multirange_in|4232|multirange_out|4233|multirange_recv|4234|multirange_send|0|-|0|-|4242|multirange_typanalyze|i|x|-1|0|0
4536|int8multirange|-1|f|m|R|f|,|0|0|-|0|6157|4231|multirange_in|4232|multirange_out|4233|multirange_recv|4234|multirange_send|0|-|0|-|4242|multirange_typanalyze|d|x|-1|0|0
4537|anymultirange|-1|f|p|P|f|,|0|0|-|0|0|4229|anymultirange_in|4230|anymultirange_out|0|-|0|-|0|-|0|-|0|-|d|x|-1|0|0
4538|anycompatiblemultirange|-1|f|p|P|f|,|0|0|-|0|0|4226|anycompatiblemultirange_in|4227|anycompatiblemultirange_out|0|-|0|-|0|-|0|-|0|-|d|x|-1|0|0
4600|pg_brin_bloom_summary|-1|f|b|Z|f|,|0|0|-|0|0|4596|brin_bloom_summary_in|4597|brin_bloom_summary_out|4598|brin_bloom_summary_recv|4599|brin_bloom_summary_send|0|-|0|-|0|-|i|x|-1|0|100
4601|pg_brin_minmax_multi_summary|-1|f|b|Z|f|,|0|0|-|0|0|4638|brin_minmax_multi_summary_in|4639|brin_minmax_multi_summary_out|4640|brin_minmax_multi_summary_recv|4641|brin_minmax_multi_summary_send|0|-|0|-|0|-|i|x|-1|0|100
5017|pg_mcv_list|-1|f|b|Z|f|,|0|0|-|0|0|5018|pg_mcv_list_in|5019|pg_mcv_list_out|5020|pg_mcv_list_recv|5021|pg_mcv_list_send|0|-|0|-|0|-|i|x|-1|0|100
5038|pg_snapshot|-1|f|b|U|f|,|0|0|-|0|5039|5055|pg_snapshot_in|5056|pg_snapshot_out|5057|pg_snapshot_recv|5058|pg_snapshot_send|0|-|0|-|0|-|d|x|-1|0|0
5039|_pg_snapshot|-1|f|b|A|f|,|0|6179|array_subscript_handler|5038|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
5069|xid8|8|t|b|U|f|,|0|0|-|0|271|5070|xid8in|5081|xid8out|5082|xid8recv|5083|xid8send|0|-|0|-|0|-|d|p|-1|0|0
5077|anycompatible|4|t|p|P|f|,|0|0|-|0|0|5086|anycompatible_in|5087|anycompatible_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
5078|anycompatiblearray|-1|f|p|P|f|,|0|0|-|0|0|5088|anycompatiblearray_in|5089|anycompatiblearray_out|5090|anycompatiblearray_recv|5091|anycompatiblearray_send|0|-|0|-|0|-|d|x|-1|0|0
5079|anycompatiblenonarray|4|t|p|P|f|,|0|0|-|0|0|5092|anycompatiblenonarray_in|5093|anycompatiblenonarray_out|0|-|0|-|0|-|0|-|0|-|i|p|-1|0|0
5080|anycompatiblerange|-1|f|p|P|f|,|0|0|-|0|0|5094|anycompatiblerange_in|5095|anycompatiblerange_out|0|-|0|-|0|-|0|-|0|-|d|x|-1|0|0
6101|pg_subscription|-1|f|c|C|f|,|6100|0|-|0|10112|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
6150|_int4multirange|-1|f|b|A|f|,|0|6179|array_subscript_handler|4451|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
6151|_nummultirange|-1|f|b|A|f|,|0|6179|array_subscript_handler|4532|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
6152|_tsmultirange|-1|f|b|A|f|,|0|6179|array_subscript_handler|4533|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
6153|_tstzmultirange|-1|f|b|A|f|,|0|6179|array_subscript_handler|4534|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
6155|_datemultirange|-1|f|b|A|f|,|0|6179|array_subscript_handler|4535|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|i|x|-1|0|0
6157|_int8multirange|-1|f|b|A|f|,|0|6179|array_subscript_handler|4536|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10000|_pg_attrdef|-1|f|b|A|f|,|0|6179|array_subscript_handler|10001|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10001|pg_attrdef|-1|f|c|C|f|,|2604|0|-|0|10000|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10002|_pg_constraint|-1|f|b|A|f|,|0|6179|array_subscript_handler|10003|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10003|pg_constraint|-1|f|c|C|f|,|2606|0|-|0|10002|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10004|_pg_inherits|-1|f|b|A|f|,|0|6179|array_subscript_handler|10005|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10005|pg_inherits|-1|f|c|C|f|,|2611|0|-|0|10004|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10006|_pg_index|-1|f|b|A|f|,|0|6179|array_subscript_handler|10007|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10007|pg_index|-1|f|c|C|f|,|2610|0|-|0|10006|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10008|_pg_operator|-1|f|b|A|f|,|0|6179|array_subscript_handler|10009|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10009|pg_operator|-1|f|c|C|f|,|2617|0|-|0|10008|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10010|_pg_opfamily|-1|f|b|A|f|,|0|6179|array_subscript_handler|10011|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10011|pg_opfamily|-1|f|c|C|f|,|2753|0|-|0|10010|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10012|_pg_opclass|-1|f|b|A|f|,|0|6179|array_subscript_handler|10013|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10013|pg_opclass|-1|f|c|C|f|,|2616|0|-|0|10012|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10014|_pg_am|-1|f|b|A|f|,|0|6179|array_subscript_handler|10015|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10015|pg_am|-1|f|c|C|f|,|2601|0|-|0|10014|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10016|_pg_amop|-1|f|b|A|f|,|0|6179|array_subscript_handler|10017|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10017|pg_amop|-1|f|c|C|f|,|2602|0|-|0|10016|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10018|_pg_amproc|-1|f|b|A|f|,|0|6179|array_subscript_handler|10019|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10019|pg_amproc|-1|f|c|C|f|,|2603|0|-|0|10018|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10020|_pg_language|-1|f|b|A|f|,|0|6179|array_subscript_handler|10021|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10021|pg_language|-1|f|c|C|f|,|2612|0|-|0|10020|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10022|_pg_largeobject_metadata|-1|f|b|A|f|,|0|6179|array_subscript_handler|10023|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10023|pg_largeobject_metadata|-1|f|c|C|f|,|2995|0|-|0|10022|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10024|_pg_largeobject|-1|f|b|A|f|,|0|6179|array_subscript_handler|10025|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10025|pg_largeobject|-1|f|c|C|f|,|2613|0|-|0|10024|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10026|_pg_aggregate|-1|f|b|A|f|,|0|6179|array_subscript_handler|10027|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10027|pg_aggregate|-1|f|c|C|f|,|2600|0|-|0|10026|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10028|_pg_statistic|-1|f|b|A|f|,|0|6179|array_subscript_handler|10029|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10029|pg_statistic|-1|f|c|C|f|,|2619|0|-|0|10028|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10030|_pg_statistic_ext|-1|f|b|A|f|,|0|6179|array_subscript_handler|10031|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10031|pg_statistic_ext|-1|f|c|C|f|,|3381|0|-|0|10030|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10032|_pg_statistic_ext_data|-1|f|b|A|f|,|0|6179|array_subscript_handler|10033|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10033|pg_statistic_ext_data|-1|f|c|C|f|,|3429|0|-|0|10032|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10034|_pg_rewrite|-1|f|b|A|f|,|0|6179|array_subscript_handler|10035|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10035|pg_rewrite|-1|f|c|C|f|,|2618|0|-|0|10034|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10036|_pg_trigger|-1|f|b|A|f|,|0|6179|array_subscript_handler|10037|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10037|pg_trigger|-1|f|c|C|f|,|2620|0|-|0|10036|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10038|_pg_event_trigger|-1|f|b|A|f|,|0|6179|array_subscript_handler|10039|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10039|pg_event_trigger|-1|f|c|C|f|,|3466|0|-|0|10038|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10040|_pg_description|-1|f|b|A|f|,|0|6179|array_subscript_handler|10041|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10041|pg_description|-1|f|c|C|f|,|2609|0|-|0|10040|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10042|_pg_cast|-1|f|b|A|f|,|0|6179|array_subscript_handler|10043|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10043|pg_cast|-1|f|c|C|f|,|2605|0|-|0|10042|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10044|_pg_enum|-1|f|b|A|f|,|0|6179|array_subscript_handler|10045|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10045|pg_enum|-1|f|c|C|f|,|3501|0|-|0|10044|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10046|_pg_namespace|-1|f|b|A|f|,|0|6179|array_subscript_handler|10047|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10047|pg_namespace|-1|f|c|C|f|,|2615|0|-|0|10046|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10048|_pg_conversion|-1|f|b|A|f|,|0|6179|array_subscript_handler|10049|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10049|pg_conversion|-1|f|c|C|f|,|2607|0|-|0|10048|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10050|_pg_depend|-1|f|b|A|f|,|0|6179|array_subscript_handler|10051|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10051|pg_depend|-1|f|c|C|f|,|2608|0|-|0|10050|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10052|_pg_database|-1|f|b|A|f|,|0|6179|array_subscript_handler|1248|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10053|_pg_db_role_setting|-1|f|b|A|f|,|0|6179|array_subscript_handler|10054|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10054|pg_db_role_setting|-1|f|c|C|f|,|2964|0|-|0|10053|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10055|_pg_tablespace|-1|f|b|A|f|,|0|6179|array_subscript_handler|10056|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10056|pg_tablespace|-1|f|c|C|f|,|1213|0|-|0|10055|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10057|_pg_authid|-1|f|b|A|f|,|0|6179|array_subscript_handler|2842|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10058|_pg_auth_members|-1|f|b|A|f|,|0|6179|array_subscript_handler|2843|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10059|_pg_shdepend|-1|f|b|A|f|,|0|6179|array_subscript_handler|10060|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10060|pg_shdepend|-1|f|c|C|f|,|1214|0|-|0|10059|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10061|_pg_shdescription|-1|f|b|A|f|,|0|6179|array_subscript_handler|10062|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10062|pg_shdescription|-1|f|c|C|f|,|2396|0|-|0|10061|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10063|_pg_ts_config|-1|f|b|A|f|,|0|6179|array_subscript_handler|10064|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10064|pg_ts_config|-1|f|c|C|f|,|3602|0|-|0|10063|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10065|_pg_ts_config_map|-1|f|b|A|f|,|0|6179|array_subscript_handler|10066|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10066|pg_ts_config_map|-1|f|c|C|f|,|3603|0|-|0|10065|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10067|_pg_ts_dict|-1|f|b|A|f|,|0|6179|array_subscript_handler|10068|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10068|pg_ts_dict|-1|f|c|C|f|,|3600|0|-|0|10067|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10069|_pg_ts_parser|-1|f|b|A|f|,|0|6179|array_subscript_handler|10070|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10070|pg_ts_parser|-1|f|c|C|f|,|3601|0|-|0|10069|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10071|_pg_ts_template|-1|f|b|A|f|,|0|6179|array_subscript_handler|10072|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10072|pg_ts_template|-1|f|c|C|f|,|3764|0|-|0|10071|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10073|_pg_extension|-1|f|b|A|f|,|0|6179|array_subscript_handler|10074|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10074|pg_extension|-1|f|c|C|f|,|3079|0|-|0|10073|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10075|_pg_foreign_data_wrapper|-1|f|b|A|f|,|0|6179|array_subscript_handler|10076|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10076|pg_foreign_data_wrapper|-1|f|c|C|f|,|2328|0|-|0|10075|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10077|_pg_foreign_server|-1|f|b|A|f|,|0|6179|array_subscript_handler|10078|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10078|pg_foreign_server|-1|f|c|C|f|,|1417|0|-|0|10077|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10079|_pg_user_mapping|-1|f|b|A|f|,|0|6179|array_subscript_handler|10080|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10080|pg_user_mapping|-1|f|c|C|f|,|1418|0|-|0|10079|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10081|_pg_foreign_table|-1|f|b|A|f|,|0|6179|array_subscript_handler|10082|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10082|pg_foreign_table|-1|f|c|C|f|,|3118|0|-|0|10081|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10083|_pg_policy|-1|f|b|A|f|,|0|6179|array_subscript_handler|10084|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10084|pg_policy|-1|f|c|C|f|,|3256|0|-|0|10083|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10085|_pg_replication_origin|-1|f|b|A|f|,|0|6179|array_subscript_handler|10086|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10086|pg_replication_origin|-1|f|c|C|f|,|6000|0|-|0|10085|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10087|_pg_default_acl|-1|f|b|A|f|,|0|6179|array_subscript_handler|10088|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10088|pg_default_acl|-1|f|c|C|f|,|826|0|-|0|10087|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10089|_pg_init_privs|-1|f|b|A|f|,|0|6179|array_subscript_handler|10090|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10090|pg_init_privs|-1|f|c|C|f|,|3394|0|-|0|10089|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10091|_pg_seclabel|-1|f|b|A|f|,|0|6179|array_subscript_handler|10092|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10092|pg_seclabel|-1|f|c|C|f|,|3596|0|-|0|10091|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10093|_pg_shseclabel|-1|f|b|A|f|,|0|6179|array_subscript_handler|4066|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10094|_pg_collation|-1|f|b|A|f|,|0|6179|array_subscript_handler|10095|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10095|pg_collation|-1|f|c|C|f|,|3456|0|-|0|10094|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10096|_pg_parameter_acl|-1|f|b|A|f|,|0|6179|array_subscript_handler|10097|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10097|pg_parameter_acl|-1|f|c|C|f|,|6243|0|-|0|10096|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10098|_pg_partitioned_table|-1|f|b|A|f|,|0|6179|array_subscript_handler|10099|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10099|pg_partitioned_table|-1|f|c|C|f|,|3350|0|-|0|10098|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10100|_pg_range|-1|f|b|A|f|,|0|6179|array_subscript_handler|10101|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10101|pg_range|-1|f|c|C|f|,|3541|0|-|0|10100|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10102|_pg_transform|-1|f|b|A|f|,|0|6179|array_subscript_handler|10103|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10103|pg_transform|-1|f|c|C|f|,|3576|0|-|0|10102|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10104|_pg_sequence|-1|f|b|A|f|,|0|6179|array_subscript_handler|10105|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10105|pg_sequence|-1|f|c|C|f|,|2224|0|-|0|10104|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10106|_pg_publication|-1|f|b|A|f|,|0|6179|array_subscript_handler|10107|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10107|pg_publication|-1|f|c|C|f|,|6104|0|-|0|10106|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10108|_pg_publication_namespace|-1|f|b|A|f|,|0|6179|array_subscript_handler|10109|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10109|pg_publication_namespace|-1|f|c|C|f|,|6237|0|-|0|10108|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10110|_pg_publication_rel|-1|f|b|A|f|,|0|6179|array_subscript_handler|10111|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10111|pg_publication_rel|-1|f|c|C|f|,|6106|0|-|0|10110|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
10112|_pg_subscription|-1|f|b|A|f|,|0|6179|array_subscript_handler|6101|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10113|_pg_subscription_rel|-1|f|b|A|f|,|0|6179|array_subscript_handler|10114|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
10114|pg_subscription_rel|-1|f|c|C|f|,|6102|0|-|0|10113|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12001|_pg_roles|-1|f|b|A|f|,|0|6179|array_subscript_handler|12002|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12002|pg_roles|-1|f|c|C|f|,|12000|0|-|0|12001|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12006|_pg_shadow|-1|f|b|A|f|,|0|6179|array_subscript_handler|12007|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12007|pg_shadow|-1|f|c|C|f|,|12005|0|-|0|12006|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12011|_pg_group|-1|f|b|A|f|,|0|6179|array_subscript_handler|12012|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12012|pg_group|-1|f|c|C|f|,|12010|0|-|0|12011|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12015|_pg_user|-1|f|b|A|f|,|0|6179|array_subscript_handler|12016|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12016|pg_user|-1|f|c|C|f|,|12014|0|-|0|12015|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12019|_pg_policies|-1|f|b|A|f|,|0|6179|array_subscript_handler|12020|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12020|pg_policies|-1|f|c|C|f|,|12018|0|-|0|12019|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12024|_pg_rules|-1|f|b|A|f|,|0|6179|array_subscript_handler|12025|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12025|pg_rules|-1|f|c|C|f|,|12023|0|-|0|12024|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12029|_pg_views|-1|f|b|A|f|,|0|6179|array_subscript_handler|12030|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12030|pg_views|-1|f|c|C|f|,|12028|0|-|0|12029|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12034|_pg_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12035|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12035|pg_tables|-1|f|c|C|f|,|12033|0|-|0|12034|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12039|_pg_matviews|-1|f|b|A|f|,|0|6179|array_subscript_handler|12040|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12040|pg_matviews|-1|f|c|C|f|,|12038|0|-|0|12039|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12044|_pg_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12045|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12045|pg_indexes|-1|f|c|C|f|,|12043|0|-|0|12044|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12049|_pg_sequences|-1|f|b|A|f|,|0|6179|array_subscript_handler|12050|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12050|pg_sequences|-1|f|c|C|f|,|12048|0|-|0|12049|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12054|_pg_stats|-1|f|b|A|f|,|0|6179|array_subscript_handler|12055|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12055|pg_stats|-1|f|c|C|f|,|12053|0|-|0|12054|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12059|_pg_stats_ext|-1|f|b|A|f|,|0|6179|array_subscript_handler|12060|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12060|pg_stats_ext|-1|f|c|C|f|,|12058|0|-|0|12059|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12064|_pg_stats_ext_exprs|-1|f|b|A|f|,|0|6179|array_subscript_handler|12065|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12065|pg_stats_ext_exprs|-1|f|c|C|f|,|12063|0|-|0|12064|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12069|_pg_publication_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12070|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12070|pg_publication_tables|-1|f|c|C|f|,|12068|0|-|0|12069|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12074|_pg_locks|-1|f|b|A|f|,|0|6179|array_subscript_handler|12075|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12075|pg_locks|-1|f|c|C|f|,|12073|0|-|0|12074|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12078|_pg_cursors|-1|f|b|A|f|,|0|6179|array_subscript_handler|12079|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12079|pg_cursors|-1|f|c|C|f|,|12077|0|-|0|12078|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12082|_pg_available_extensions|-1|f|b|A|f|,|0|6179|array_subscript_handler|12083|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12083|pg_available_extensions|-1|f|c|C|f|,|12081|0|-|0|12082|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12086|_pg_available_extension_versions|-1|f|b|A|f|,|0|6179|array_subscript_handler|12087|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12087|pg_available_extension_versions|-1|f|c|C|f|,|12085|0|-|0|12086|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12091|_pg_prepared_xacts|-1|f|b|A|f|,|0|6179|array_subscript_handler|12092|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12092|pg_prepared_xacts|-1|f|c|C|f|,|12090|0|-|0|12091|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12096|_pg_prepared_statements|-1|f|b|A|f|,|0|6179|array_subscript_handler|12097|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12097|pg_prepared_statements|-1|f|c|C|f|,|12095|0|-|0|12096|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12100|_pg_seclabels|-1|f|b|A|f|,|0|6179|array_subscript_handler|12101|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12101|pg_seclabels|-1|f|c|C|f|,|12099|0|-|0|12100|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12105|_pg_settings|-1|f|b|A|f|,|0|6179|array_subscript_handler|12106|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12106|pg_settings|-1|f|c|C|f|,|12104|0|-|0|12105|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12111|_pg_file_settings|-1|f|b|A|f|,|0|6179|array_subscript_handler|12112|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12112|pg_file_settings|-1|f|c|C|f|,|12110|0|-|0|12111|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12115|_pg_hba_file_rules|-1|f|b|A|f|,|0|6179|array_subscript_handler|12116|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12116|pg_hba_file_rules|-1|f|c|C|f|,|12114|0|-|0|12115|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12119|_pg_ident_file_mappings|-1|f|b|A|f|,|0|6179|array_subscript_handler|12120|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12120|pg_ident_file_mappings|-1|f|c|C|f|,|12118|0|-|0|12119|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12123|_pg_timezone_abbrevs|-1|f|b|A|f|,|0|6179|array_subscript_handler|12124|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12124|pg_timezone_abbrevs|-1|f|c|C|f|,|12122|0|-|0|12123|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12127|_pg_timezone_names|-1|f|b|A|f|,|0|6179|array_subscript_handler|12128|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12128|pg_timezone_names|-1|f|c|C|f|,|12126|0|-|0|12127|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12131|_pg_config|-1|f|b|A|f|,|0|6179|array_subscript_handler|12132|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12132|pg_config|-1|f|c|C|f|,|12130|0|-|0|12131|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12135|_pg_shmem_allocations|-1|f|b|A|f|,|0|6179|array_subscript_handler|12136|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12136|pg_shmem_allocations|-1|f|c|C|f|,|12134|0|-|0|12135|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12139|_pg_shmem_allocations_numa|-1|f|b|A|f|,|0|6179|array_subscript_handler|12140|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12140|pg_shmem_allocations_numa|-1|f|c|C|f|,|12138|0|-|0|12139|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12143|_pg_backend_memory_contexts|-1|f|b|A|f|,|0|6179|array_subscript_handler|12144|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12144|pg_backend_memory_contexts|-1|f|c|C|f|,|12142|0|-|0|12143|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12147|_pg_stat_all_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12148|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12148|pg_stat_all_tables|-1|f|c|C|f|,|12146|0|-|0|12147|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12152|_pg_stat_xact_all_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12153|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12153|pg_stat_xact_all_tables|-1|f|c|C|f|,|12151|0|-|0|12152|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12157|_pg_stat_sys_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12158|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12158|pg_stat_sys_tables|-1|f|c|C|f|,|12156|0|-|0|12157|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12162|_pg_stat_xact_sys_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12163|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12163|pg_stat_xact_sys_tables|-1|f|c|C|f|,|12161|0|-|0|12162|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12166|_pg_stat_user_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12167|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12167|pg_stat_user_tables|-1|f|c|C|f|,|12165|0|-|0|12166|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12171|_pg_stat_xact_user_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12172|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12172|pg_stat_xact_user_tables|-1|f|c|C|f|,|12170|0|-|0|12171|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12175|_pg_statio_all_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12176|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12176|pg_statio_all_tables|-1|f|c|C|f|,|12174|0|-|0|12175|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12180|_pg_statio_sys_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12181|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12181|pg_statio_sys_tables|-1|f|c|C|f|,|12179|0|-|0|12180|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12184|_pg_statio_user_tables|-1|f|b|A|f|,|0|6179|array_subscript_handler|12185|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12185|pg_statio_user_tables|-1|f|c|C|f|,|12183|0|-|0|12184|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12188|_pg_stat_all_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12189|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12189|pg_stat_all_indexes|-1|f|c|C|f|,|12187|0|-|0|12188|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12193|_pg_stat_sys_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12194|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12194|pg_stat_sys_indexes|-1|f|c|C|f|,|12192|0|-|0|12193|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12197|_pg_stat_user_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12198|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12198|pg_stat_user_indexes|-1|f|c|C|f|,|12196|0|-|0|12197|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12201|_pg_statio_all_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12202|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12202|pg_statio_all_indexes|-1|f|c|C|f|,|12200|0|-|0|12201|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12206|_pg_statio_sys_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12207|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12207|pg_statio_sys_indexes|-1|f|c|C|f|,|12205|0|-|0|12206|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12210|_pg_statio_user_indexes|-1|f|b|A|f|,|0|6179|array_subscript_handler|12211|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12211|pg_statio_user_indexes|-1|f|c|C|f|,|12209|0|-|0|12210|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12214|_pg_statio_all_sequences|-1|f|b|A|f|,|0|6179|array_subscript_handler|12215|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12215|pg_statio_all_sequences|-1|f|c|C|f|,|12213|0|-|0|12214|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12219|_pg_statio_sys_sequences|-1|f|b|A|f|,|0|6179|array_subscript_handler|12220|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12220|pg_statio_sys_sequences|-1|f|c|C|f|,|12218|0|-|0|12219|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12223|_pg_statio_user_sequences|-1|f|b|A|f|,|0|6179|array_subscript_handler|12224|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12224|pg_statio_user_sequences|-1|f|c|C|f|,|12222|0|-|0|12223|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12227|_pg_stat_activity|-1|f|b|A|f|,|0|6179|array_subscript_handler|12228|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12228|pg_stat_activity|-1|f|c|C|f|,|12226|0|-|0|12227|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12232|_pg_stat_replication|-1|f|b|A|f|,|0|6179|array_subscript_handler|12233|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12233|pg_stat_replication|-1|f|c|C|f|,|12231|0|-|0|12232|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12237|_pg_stat_slru|-1|f|b|A|f|,|0|6179|array_subscript_handler|12238|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12238|pg_stat_slru|-1|f|c|C|f|,|12236|0|-|0|12237|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12241|_pg_stat_wal_receiver|-1|f|b|A|f|,|0|6179|array_subscript_handler|12242|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12242|pg_stat_wal_receiver|-1|f|c|C|f|,|12240|0|-|0|12241|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12245|_pg_stat_recovery_prefetch|-1|f|b|A|f|,|0|6179|array_subscript_handler|12246|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12246|pg_stat_recovery_prefetch|-1|f|c|C|f|,|12244|0|-|0|12245|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12249|_pg_stat_subscription|-1|f|b|A|f|,|0|6179|array_subscript_handler|12250|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12250|pg_stat_subscription|-1|f|c|C|f|,|12248|0|-|0|12249|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12254|_pg_stat_ssl|-1|f|b|A|f|,|0|6179|array_subscript_handler|12255|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12255|pg_stat_ssl|-1|f|c|C|f|,|12253|0|-|0|12254|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12258|_pg_stat_gssapi|-1|f|b|A|f|,|0|6179|array_subscript_handler|12259|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12259|pg_stat_gssapi|-1|f|c|C|f|,|12257|0|-|0|12258|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12262|_pg_replication_slots|-1|f|b|A|f|,|0|6179|array_subscript_handler|12263|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12263|pg_replication_slots|-1|f|c|C|f|,|12261|0|-|0|12262|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12267|_pg_stat_replication_slots|-1|f|b|A|f|,|0|6179|array_subscript_handler|12268|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12268|pg_stat_replication_slots|-1|f|c|C|f|,|12266|0|-|0|12267|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12271|_pg_stat_database|-1|f|b|A|f|,|0|6179|array_subscript_handler|12272|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12272|pg_stat_database|-1|f|c|C|f|,|12270|0|-|0|12271|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12276|_pg_stat_database_conflicts|-1|f|b|A|f|,|0|6179|array_subscript_handler|12277|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12277|pg_stat_database_conflicts|-1|f|c|C|f|,|12275|0|-|0|12276|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12280|_pg_stat_user_functions|-1|f|b|A|f|,|0|6179|array_subscript_handler|12281|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12281|pg_stat_user_functions|-1|f|c|C|f|,|12279|0|-|0|12280|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12285|_pg_stat_xact_user_functions|-1|f|b|A|f|,|0|6179|array_subscript_handler|12286|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12286|pg_stat_xact_user_functions|-1|f|c|C|f|,|12284|0|-|0|12285|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12290|_pg_stat_archiver|-1|f|b|A|f|,|0|6179|array_subscript_handler|12291|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12291|pg_stat_archiver|-1|f|c|C|f|,|12289|0|-|0|12290|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12294|_pg_stat_bgwriter|-1|f|b|A|f|,|0|6179|array_subscript_handler|12295|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12295|pg_stat_bgwriter|-1|f|c|C|f|,|12293|0|-|0|12294|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12298|_pg_stat_checkpointer|-1|f|b|A|f|,|0|6179|array_subscript_handler|12299|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12299|pg_stat_checkpointer|-1|f|c|C|f|,|12297|0|-|0|12298|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12302|_pg_stat_io|-1|f|b|A|f|,|0|6179|array_subscript_handler|12303|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12303|pg_stat_io|-1|f|c|C|f|,|12301|0|-|0|12302|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12306|_pg_stat_wal|-1|f|b|A|f|,|0|6179|array_subscript_handler|12307|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12307|pg_stat_wal|-1|f|c|C|f|,|12305|0|-|0|12306|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12310|_pg_stat_progress_analyze|-1|f|b|A|f|,|0|6179|array_subscript_handler|12311|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12311|pg_stat_progress_analyze|-1|f|c|C|f|,|12309|0|-|0|12310|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12315|_pg_stat_progress_vacuum|-1|f|b|A|f|,|0|6179|array_subscript_handler|12316|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12316|pg_stat_progress_vacuum|-1|f|c|C|f|,|12314|0|-|0|12315|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12320|_pg_stat_progress_cluster|-1|f|b|A|f|,|0|6179|array_subscript_handler|12321|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12321|pg_stat_progress_cluster|-1|f|c|C|f|,|12319|0|-|0|12320|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12325|_pg_stat_progress_create_index|-1|f|b|A|f|,|0|6179|array_subscript_handler|12326|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12326|pg_stat_progress_create_index|-1|f|c|C|f|,|12324|0|-|0|12325|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12330|_pg_stat_progress_basebackup|-1|f|b|A|f|,|0|6179|array_subscript_handler|12331|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12331|pg_stat_progress_basebackup|-1|f|c|C|f|,|12329|0|-|0|12330|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12334|_pg_stat_progress_copy|-1|f|b|A|f|,|0|6179|array_subscript_handler|12335|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12335|pg_stat_progress_copy|-1|f|c|C|f|,|12333|0|-|0|12334|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12339|_pg_user_mappings|-1|f|b|A|f|,|0|6179|array_subscript_handler|12340|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12340|pg_user_mappings|-1|f|c|C|f|,|12338|0|-|0|12339|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12344|_pg_replication_origin_status|-1|f|b|A|f|,|0|6179|array_subscript_handler|12345|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12345|pg_replication_origin_status|-1|f|c|C|f|,|12343|0|-|0|12344|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12348|_pg_stat_subscription_stats|-1|f|b|A|f|,|0|6179|array_subscript_handler|12349|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12349|pg_stat_subscription_stats|-1|f|c|C|f|,|12347|0|-|0|12348|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12352|_pg_wait_events|-1|f|b|A|f|,|0|6179|array_subscript_handler|12353|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12353|pg_wait_events|-1|f|c|C|f|,|12351|0|-|0|12352|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0
12356|_pg_aios|-1|f|b|A|f|,|0|6179|array_subscript_handler|12357|0|750|array_in|751|array_out|2400|array_recv|2401|array_send|0|-|0|-|3816|array_typanalyze|d|x|-1|0|0
12357|pg_aios|-1|f|c|C|f|,|12355|0|-|0|12356|2290|record_in|2291|record_out|2402|record_recv|2403|record_send|0|-|0|-|0|-|d|x|-1|0|0"#;

/// The rows, in `pg_type`'s columns.
pub(super) fn rows() -> Vec<Row<'static>> {
    let lines: Vec<Vec<&str>> = TYPES.lines().map(|l| l.split('|').collect()).collect();
    let num = |f: &str| f.parse::<i64>().unwrap_or(0);
    let mut out = Vec::new();
    for f in &lines {
        let elem = num(f[11]);
        let proc = |i: usize| Value::RegProc(num(f[i]), String::from(f[i + 1]).into_boxed_str());
        let flag = |s: &str| Value::Bool(s == "t");
        out.push(Row::new(alloc::vec![
            Value::BigInt(num(f[0])),
            Value::text::<String>(f[1].into()),
            Value::BigInt(11),
            Value::BigInt(10),
            Value::SmallInt(i16::try_from(num(f[2])).unwrap_or(-1)),
            flag(f[3]),
            super::char1(f[4]),
            super::char1(f[5]),
            flag(f[6]),
            Value::Bool(true),
            super::char1(f[7]),
            Value::BigInt(num(f[8])),
            proc(9),
            Value::BigInt(elem),
            Value::BigInt(num(f[12])),
            proc(13),
            proc(15),
            proc(17),
            proc(19),
            proc(21),
            proc(23),
            proc(25),
            super::char1(f[27]),
            super::char1(f[28]),
            Value::Bool(false),
            Value::BigInt(0),
            Value::Int(i32::try_from(num(f[29])).unwrap_or(-1)),
            Value::Int(i32::try_from(num(f[30])).unwrap_or(0)),
            Value::BigInt(num(f[31])),
            Value::Null,
            Value::Null,
            Value::Null,
        ]));
    }
    out
}

/// The name `format_type` gives a built-in type: its own, and an array
/// (`_x`, unlike `int2vector`, which also has an element) as its
/// element's with `[]`.
pub(crate) fn name(oid: i64) -> Option<String> {
    let f = fields(oid)?;
    match f[11].parse::<i64>().unwrap_or(0) {
        elem if elem != 0 && f[1].starts_with('_') => Some(alloc::format!("{}[]", name(elem)?)),
        _ => Some(String::from(f[1])),
    }
}

fn fields(oid: i64) -> Option<Vec<&'static str>> {
    TYPES
        .lines()
        .map(|l| l.split('|').collect::<Vec<_>>())
        .find(|f| f[0].parse::<i64>().ok() == Some(oid))
}

/// A built-in type's own `typname`, `_int4` for `integer[]`.
pub(crate) fn typname(oid: i64) -> Option<&'static str> {
    fields(oid).map(|f| f[1])
}

/// The built-in type a name spells, an array as `x[]` or `_x`.
pub(crate) fn oid_of(written: &str) -> Option<i64> {
    let lower = written.trim().to_ascii_lowercase();
    let typname = match lower.strip_suffix("[]") {
        Some(elem) => alloc::format!("_{elem}"),
        None => lower,
    };
    TYPES.lines().find_map(|l| {
        let mut f = l.split('|');
        let oid = f.next()?;
        (f.next()? == typname).then(|| oid.parse().ok()).flatten()
    })
}

/// How a built-in type is laid out: `typlen`, `typbyval`, `typalign` and
/// `typstorage`.
pub(crate) fn layout(oid: i64) -> Option<(i16, bool, &'static str, &'static str)> {
    TYPES.lines().find_map(|l| {
        let f: Vec<&'static str> = l.split('|').collect();
        (f[0].parse::<i64>().ok()? == oid)
            .then(|| (f[2].parse().unwrap_or(-1), f[3] == "t", f[27], f[28]))
    })
}
