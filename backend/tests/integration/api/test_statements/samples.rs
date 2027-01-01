//! One made-up statement per layout. `|` stands cells apart and `¦` is a printed bar.

use super::pdf;
use lopdf::Document;
use master_of_coin_backend::services::statement::StatementBank;

pub const AMEX: [&str; 3] = [
    "
American Express Banking Corp.
Statement of Account
Prepared for|||Membership Number
A N OTHER|||XXXX-XXXXXX-00000
Statement Period From December 20 to January 19, 2026
Opening Balance Rs|New Credits Rs|New Debits Rs|Closing Balance Rs
5,000.00 - |5,120.00 +|1,24,470.50 =|1,24,350.50
Details|||Amount Rs
",
    "
Details|||Amount Rs
December18 PAPER LANE STATIONERS PUNE|||1,20,000.00
December29 PAYMENT RECEIVED. THANK YOU|||5,000.00
|||CR
January03 BLUE KETTLE CAFE PUNE|||470.50
January 11 CORNER BOOKS ONLINE|||4,000.00
REFERENCE 00000
January15 CORNER BOOKS ONLINE|||120.00
REFUND 00000|||CR
",
    "
Most Important Terms and Conditions
Illustration of how finance charges are worked out
January05 Purchase of a television|||15,000.00
January10 Part payment of the amount due|||2,000.00
CR
",
];

pub const HDFC: [&str; 1] = ["
HDFC Bank Credit Cards GSTIN: 00AAAAA0000A0A0
Statement Date 14 Dec, 2026
Billing Period 15 Nov, 2026 - 14 Dec, 2026
_
C12,000.00  C12,500.00 + C3,210.00 + C99.00 =
C2,809.00
Domestic Transactions
DATE & TIME|TRANSACTION DESCRIPTION|||AMOUNT
18/11/2026¦ 10:15 PAYMENT RECEIVED BY UPI|||+ C 12,000.00
20/11/2026¦ 21:40 BLUE KETTLE CAFE PUNE + 6|||C 210.00
GREEN BASKET GROCERS WITH A VERY LONG NAME
24/11/2026¦ 09:05 + 60|||C 3,000.00
25/11/2026¦ 11:00 CORNER BOOKS REFUND|||+ C 500.00
14/12/2026¦ 00:00 LATE FEE|||C 99.00
"];

pub const ICICI: [&str; 1] = ["
ICICI Bank Credit Card Statement
Pay within 18 days of the statement date 18 days at most
STATEMENT DATE
December 14, 2026 Offers on your card this month
Statement period : November 15, 2026 to December 14, 2026
Total Amount due Previous Balance Purchases / Charges Cash Advances Payments / Credits
= + + -
`3,810.00
`1,500.00 `4,310.00 `0.00 `2,000.00
Date SerNo. Transaction Details|||Amount (in`)
18/11/2026 10000000001 UPI Payment received 0|||2,000.00 CR
20/11/2026 10000000002 BLUE KETTLE CAFE PUNE IN 4|||210.00
24/11/2026 10000000003 SKYLINE AIRLINES DELHI IN 82|||4,100.00
"];

/// Nothing owed before: a zero has no `Dr` or `Cr`, and a limit is printed beside it.
pub const YES_FROM_ZERO: &str = "
YES BANK Credit Card Statement
Statement Date : 14/12/2026
Statement Period : 15/11/2026 To 14/12/2026
Previous Balance :
Rs. 90,000.00 Rs. 0.00
Current Purchases / Cash Advance & Other Charges :
Rs. 20,000.00 Rs. 330.00 Dr
Payment & Credits Received :
Rs. 0.00
Total Amount Due:
Rs. 330.00 Dr
Statement Details
21/11/2026 BLUE KETTLE CAFE PUNE - Ref No: 0000002 Dining|||330.00 Dr
";

pub const INDUSIND: [&str; 1] = ["
IndusInd Bank Credit Card Statement
Statement Date
14/12/2026
Previous Balance
1,500.00 DR
Total Outstanding
Credit Limit
1,260.50 DR
Date Transaction Details|||Amount (in Rs)
18/11/2026 PAYMENT THANK YOU PAYMENTS 0|||1,500.00 CR
20/11/2026 CORNER PHARMACY PUNE IN MEDICAL 12|||1,260.00 DR
21/11/2026 INTEREST ADJUSTMENT CHARGES 0|||.50 DR
"];

pub const SBI: [&str; 1] = ["
SBI Card Statement
ACCOUNT SUMMARY
Previous Balance Payments Purchases Fees Total Outstanding
5,000.00 5,000.00 6,879.50 118.00 6,997.50
TRANSACTIONS for Statement Period: 11 Nov 26 to 10 Dec 26
18 Nov 26 PAYMENT RECEIVED|||5,000.00 C
20 Nov 26 PAPER LANE STATIONERS PUNE IN|||1,499.00 D
28 Nov 26 SKYLINE AIRLINES DELHI IN|||5,380.50 D
10 Dec 26 LATE FEE|||100.00 D
IGST DB @ 18.00%|||18.00 D
"];

pub const YES: [&str; 1] = ["
YES BANK Credit Card Statement
Statement Date : 14/12/2026
Statement Period : 15/11/2026 To 14/12/2026
Previous Balance : Rs. 900.00 Dr
Current Purchases / Cash Advance & Other Charges :
Rs. 0.00 Rs. 1,330.00 Dr
Payment & Credits Received : Rs. 957.25 Cr
Total Amount Due:
Rs. 1,272.75 Dr
Statement Details
20/11/2026 PAYMENT RECEIVED - Ref No: 0000001|||900.00 Cr
21/11/2026 BLUE KETTLE CAFE PUNE - Ref No: 0000002 Dining|||330.00 Dr
GREEN BASKET GROCERS KORAMANGALA BRANCH - Ref No:
24/11/2026 0000003 Groceries|||1,000.00 Dr
25/11/2026 BLUE KETTLE CAFE REFUND - Ref No: 0000004|||50.00 Cr
REVERSAL OF A MARKUP FEE ON A PURCHASE ABROAD - Ref No:
26/11/2026|||7.25 Cr
XX000005
"];

pub fn of(bank: StatementBank) -> Document {
    pdf::pages(match bank {
        StatementBank::AmexIndia => &AMEX,
        StatementBank::Hdfc => &HDFC,
        StatementBank::Icici => &ICICI,
        StatementBank::Indusind => &INDUSIND,
        StatementBank::SbiCard => &SBI,
        StatementBank::YesBank => &YES,
    })
}
